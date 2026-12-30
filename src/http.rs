//! One slow, careful HTTP client: rate limit, full request log, replay on resume, early stop.
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::fs::{File, OpenOptions};
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard};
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
    /// Requests at the same time, 0 = as many as the rate needs.
    pub threads: usize,
    pub timeout: u64,
    pub max_requests: u64,
    pub headers: Vec<(String, String)>,
    pub proxy: Option<String>,
    pub insecure: bool,
    pub user_agent: String,
}

/// One question for the server. `vary` is the tested name: it is taken out before two pages are compared.
pub struct Ask<'a> {
    pub method: &'a str,
    pub path: String,
    pub vary: &'a str,
    pub why: &'a str,
    /// Use the answer from an earlier run or an earlier question, if there is one.
    pub replay: bool,
}

pub struct Client {
    agent: ureq::Agent,
    opt: Options,
    threads: usize,
    log: Mutex<File>,
    old: Mutex<HashMap<(String, String), Answer>>,
    next_slot: Mutex<Option<Instant>>,
    halted: AtomicBool,
    sent: AtomicU64,
    replayed: AtomicU64,
}

/// A thread that panicked cannot leave half-written data behind here, so the lock stays usable.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Client {
    pub fn new(opt: Options, log_path: &Path) -> Result<Client, Stop> {
        let mut old = HashMap::new();
        if let Ok(f) = File::open(log_path) {
            for line in BufReader::new(f).lines().map_while(Result::ok) {
                if let Ok(LogLine { method, path, answer: Some(a), .. }) = serde_json::from_str::<LogLine>(&line) {
                    if !is_down(a.status) {
                        old.insert((method, path), a);
                    }
                }
            }
        }
        let log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_path)
            .map_err(|e| Stop::Other(format!("cannot write {}: {e}", log_path.display())))?;
        let proxy = match &opt.proxy {
            Some(p) => Some(ureq::Proxy::new(p).map_err(|e| Stop::Other(format!("bad proxy: {e}")))?),
            None => None,
        };
        // At the slow default rate one connection is enough. Fast scans need more to reach their rate.
        let threads = if opt.threads > 0 { opt.threads } else { ((opt.rate / 2.0).ceil() as usize).clamp(1, 20) };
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
            .max_idle_connections_per_host(threads)
            .max_idle_connections(threads)
            .timeout_global(Some(Duration::from_secs(opt.timeout)))
            .user_agent(opt.user_agent.as_str())
            .proxy(proxy)
            .tls_config(tls)
            .build()
            .into();
        Ok(Client {
            agent,
            opt,
            threads,
            log: Mutex::new(log),
            old: Mutex::new(old),
            next_slot: Mutex::new(None),
            halted: AtomicBool::new(false),
            sent: AtomicU64::new(0),
            replayed: AtomicU64::new(0),
        })
    }

    pub fn origin(&self) -> &str {
        &self.opt.origin
    }
    pub fn sent(&self) -> u64 {
        self.sent.load(Relaxed)
    }
    pub fn replayed(&self) -> u64 {
        self.replayed.load(Relaxed)
    }
    /// How many questions are worth asking together.
    pub fn threads(&self) -> usize {
        self.threads
    }

    /// Normal request: any "server is down" answer ends the scan.
    pub fn get(&self, ask: &Ask) -> Result<Answer, Stop> {
        let a = self.get_any(ask)?;
        if is_down(a.status) {
            self.halted.store(true, Relaxed);
            return Err(Stop::Down(a.status));
        }
        Ok(a)
    }

    /// Many requests, answers in the same order. Nothing new is sent after the first problem.
    pub fn many(&self, asks: &[Ask]) -> Result<Vec<Answer>, Stop> {
        if self.threads == 1 || asks.len() < 2 {
            return asks.iter().map(|a| self.get(a)).collect();
        }
        let next = AtomicUsize::new(0);
        let answers: Vec<Mutex<Option<Answer>>> = asks.iter().map(|_| Mutex::new(None)).collect();
        let problem: Mutex<Option<Stop>> = Mutex::new(None);
        std::thread::scope(|s| {
            for _ in 0..self.threads.min(asks.len()) {
                s.spawn(|| loop {
                    let i = next.fetch_add(1, Relaxed);
                    if i >= asks.len() || self.halted.load(Relaxed) {
                        return;
                    }
                    match self.get(&asks[i]) {
                        Ok(a) => *lock(&answers[i]) = Some(a),
                        Err(e) => {
                            self.halted.store(true, Relaxed);
                            lock(&problem).get_or_insert(e);
                            return;
                        }
                    }
                });
            }
        });
        if let Some(e) = lock(&problem).take() {
            return Err(e);
        }
        answers.into_iter().map(|m| lock(&m).take().ok_or_else(|| Stop::Other("the scan was stopped".into()))).collect()
    }

    /// Same as `get`, but 429/502/503/504 come back as an answer.
    pub fn get_any(&self, ask: &Ask) -> Result<Answer, Stop> {
        let key = (ask.method.to_string(), ask.path.clone());
        if ask.replay {
            if let Some(a) = lock(&self.old).get(&key) {
                self.replayed.fetch_add(1, Relaxed);
                return Ok(a.clone());
            }
        }
        let mut last_error = String::new();
        for attempt in 0..3 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_secs(2));
            }
            self.wait();
            if self.halted.load(Relaxed) {
                return Err(Stop::Other("the scan was stopped".into()));
            }
            if self.sent.fetch_add(1, Relaxed) >= self.opt.max_requests {
                self.sent.fetch_sub(1, Relaxed);
                return Err(Stop::Budget(self.opt.max_requests));
            }
            let started = Instant::now();
            let time = chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            let result = self.send(ask);
            let (answer, error) = match result {
                Ok(a) => (Some(a), None),
                Err(e) => (None, Some(e)),
            };
            self.write(&LogLine {
                time,
                method: ask.method.into(),
                path: ask.path.clone(),
                why: ask.why.into(),
                ms: started.elapsed().as_millis() as u64,
                answer: answer.clone(),
                error: error.clone(),
            })?;
            if let Some(a) = answer {
                if !is_down(a.status) {
                    lock(&self.old).insert(key, Answer { body: vec![], ..a.clone() });
                }
                return Ok(a);
            }
            last_error = error.unwrap_or_default();
        }
        Err(Stop::NoAnswer(last_error))
    }

    fn write(&self, line: &LogLine) -> Result<(), Stop> {
        let s = serde_json::to_string(line).map_err(|e| Stop::Other(e.to_string()))?;
        writeln!(lock(&self.log), "{s}").map_err(|e| Stop::Other(format!("cannot write the request log: {e}")))
    }

    /// Every request takes the next free slot, so all threads together keep the rate.
    fn wait(&self) {
        let gap = Duration::from_secs_f64(1.0 / self.opt.rate);
        let now = Instant::now();
        let slot = {
            let mut next = lock(&self.next_slot);
            let slot = next.map_or(now, |t| t.max(now));
            *next = Some(slot + gap);
            slot
        };
        std::thread::sleep(slot.saturating_duration_since(now));
    }

    fn send(&self, ask: &Ask) -> Result<Answer, String> {
        let mut req = ureq::http::Request::builder().method(ask.method).uri(format!("{}{}", self.opt.origin, ask.path));
        for (k, v) in &self.opt.headers {
            req = req.header(k, v);
        }
        let req = req.body(()).map_err(|e| e.to_string())?;
        let res = self.agent.run(req).map_err(|e| e.to_string())?;
        let status = res.status().as_u16();
        let location = res.headers().get("location").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        let mut body = Vec::new();
        res.into_body().into_reader().take(MAX_BODY).read_to_end(&mut body).map_err(|e| e.to_string())?;
        Ok(Answer { status, location, body_len: body.len(), sig: signature(&body, ask.vary), body })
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
