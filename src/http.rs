//! One slow, careful HTTP client: rate limit, full request log, replay on resume, early stop.
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::fs::{File, OpenOptions};
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};
use ureq::tls::{TlsConfig, TlsProvider};

const MAX_BODY: u64 = 1024 * 1024;

#[derive(Debug)]
pub enum Stop {
    Down(u16),
    NoAnswer(String),
    Changed(String),
    Budget(u64),
    Other(String),
}

impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Stop::Down(s) => write!(f, "the server answered {s}, so the scan stopped"),
            Stop::NoAnswer(e) => write!(f, "three tries in a row failed ({e}), so the scan stopped"),
            Stop::Changed(e) => write!(f, "the server now answers differently ({e}), so results would be unreliable"),
            Stop::Budget(n) => write!(f, "the limit of {n} requests was reached (--max-requests)"),
            Stop::Other(e) => write!(f, "{e}"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Answer {
    pub status: u16,
    pub location: String,
    pub body_len: usize,
    /// Hash of the body without the tested name and without digits.
    pub sig: u64,
    #[serde(skip)]
    pub body: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
struct LogLine {
    time: String,
    method: String,
    path: String,
    why: String,
    ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    answer: Option<Answer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

pub struct Options {
    pub origin: String,
    pub rate: f64,
    pub timeout: u64,
    pub max_requests: u64,
    pub headers: Vec<(String, String)>,
    pub proxy: Option<String>,
    pub insecure: bool,
    pub user_agent: String,
}

pub struct Client {
    agent: ureq::Agent,
    opt: Options,
    log: File,
    old: HashMap<(String, String), Answer>,
    last: Option<Instant>,
    pub sent: u64,
    pub replayed: u64,
}

impl Client {
    pub fn new(opt: Options, log_path: &Path) -> Result<Client, Stop> {
        let other = |e: String| Stop::Other(e);
        let mut old = HashMap::new();
        if let Ok(f) = File::open(log_path) {
            for line in BufReader::new(f).lines().map_while(Result::ok) {
                if let Ok(l) = serde_json::from_str::<LogLine>(&line) {
                    match l.answer {
                        Some(a) if !is_down(a.status) => {
                            old.insert((l.method, l.path), a);
                        }
                        _ => {}
                    }
                }
            }
        }
        let log = OpenOptions::new().create(true).append(true).open(log_path)
            .map_err(|e| other(format!("cannot write {}: {e}", log_path.display())))?;
        let proxy = match &opt.proxy {
            Some(p) => Some(ureq::Proxy::new(p).map_err(|e| other(format!("bad proxy: {e}")))?),
            None => None,
        };
        let tls = TlsConfig::builder()
            .provider(TlsProvider::NativeTls)
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .disable_verification(opt.insecure)
            .build();
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .allow_non_standard_methods(true)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .timeout_global(Some(Duration::from_secs(opt.timeout)))
            .user_agent(opt.user_agent.as_str())
            .proxy(proxy)
            .tls_config(tls)
            .build()
            .into();
        Ok(Client { agent, opt, log, old, last: None, sent: 0, replayed: 0 })
    }

    pub fn origin(&self) -> &str {
        &self.opt.origin
    }

    /// Normal request: any "server is down" answer ends the scan.
    pub fn get(&mut self, method: &str, path: &str, vary: &str, why: &str) -> Result<Answer, Stop> {
        let a = self.get_any(method, path, vary, why, true)?;
        if is_down(a.status) { Err(Stop::Down(a.status)) } else { Ok(a) }
    }

    /// Same, but 429/502/503/504 come back as an answer. `replay` = use the log of an earlier run.
    pub fn get_any(&mut self, method: &str, path: &str, vary: &str, why: &str, replay: bool) -> Result<Answer, Stop> {
        if replay {
            if let Some(a) = self.old.get(&(method.to_string(), path.to_string())) {
                self.replayed += 1;
                return Ok(a.clone());
            }
        }
        let mut last_error = String::new();
        for attempt in 0..3 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_secs(2));
            }
            if self.sent >= self.opt.max_requests {
                return Err(Stop::Budget(self.opt.max_requests));
            }
            self.wait();
            self.sent += 1;
            let started = Instant::now();
            let time = chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            let result = self.send(method, path, vary);
            let mut line = LogLine {
                time, method: method.into(), path: path.into(), why: why.into(),
                ms: started.elapsed().as_millis() as u64, answer: None, error: None,
            };
            match result {
                Ok(a) => {
                    line.answer = Some(a.clone());
                    self.write(&line)?;
                    if !is_down(a.status) {
                        self.old.insert((method.into(), path.into()), a.clone());
                    }
                    return Ok(a);
                }
                Err(e) => {
                    line.error = Some(e.clone());
                    self.write(&line)?;
                    last_error = e;
                }
            }
        }
        Err(Stop::NoAnswer(last_error))
    }

    fn write(&mut self, line: &LogLine) -> Result<(), Stop> {
        let s = serde_json::to_string(line).map_err(|e| Stop::Other(e.to_string()))?;
        writeln!(self.log, "{s}").map_err(|e| Stop::Other(format!("cannot write the request log: {e}")))
    }

    fn wait(&mut self) {
        let gap = Duration::from_secs_f64(1.0 / self.opt.rate);
        if let Some(t) = self.last {
            let gone = t.elapsed();
            if gone < gap {
                std::thread::sleep(gap - gone);
            }
        }
        self.last = Some(Instant::now());
    }

    fn send(&self, method: &str, path: &str, vary: &str) -> Result<Answer, String> {
        let mut req = ureq::http::Request::builder().method(method).uri(format!("{}{path}", self.opt.origin));
        for (k, v) in &self.opt.headers {
            req = req.header(k, v);
        }
        let req = req.body(()).map_err(|e| e.to_string())?;
        let res = self.agent.run(req).map_err(|e| e.to_string())?;
        let status = res.status().as_u16();
        let location = res.headers().get("location").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        let mut body = Vec::new();
        res.into_body().into_reader().take(MAX_BODY).read_to_end(&mut body).map_err(|e| e.to_string())?;
        Ok(Answer { status, location, body_len: body.len(), sig: signature(&body, vary), body })
    }
}

pub fn is_down(status: u16) -> bool {
    matches!(status, 429 | 502 | 503 | 504)
}

fn signature(body: &[u8], vary: &str) -> u64 {
    let mut text = String::from_utf8_lossy(body).to_lowercase();
    if !vary.is_empty() {
        text = text.replace(&vary.to_lowercase(), "").replace(&encode(vary).to_lowercase(), "");
    }
    text.retain(|c| !c.is_ascii_digit());
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

/// Percent-encode what cannot stand in a path. `*` and `~` stay, the check needs them raw.
pub fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~*!$'()@&+,;=:".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encoding() {
        assert_eq!(encode("A?B C%~1*"), "A%3FB%20C%25~1*");
    }
    #[test]
    fn signature_ignores_the_tested_name_and_digits() {
        assert_eq!(signature(b"File ABC not found 12:01", "abc"), signature(b"File XYZ not found 12:55", "xyz"));
        assert_ne!(signature(b"Bad request", ""), signature(b"Not found", ""));
    }
}
