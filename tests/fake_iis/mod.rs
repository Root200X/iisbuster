//! A small server that answers like IIS 10 did in our lab. It holds only names, no files.
use iisbuster::shortname::{checksum, short_form};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub struct Site {
    /// Paths; folders end with `/`.
    pub entries: Vec<&'static str>,
    pub down: Vec<&'static str>,
    /// Requests after which everything answers 503.
    pub die_after: Option<usize>,
    /// Names containing this word get 403, existing or not.
    pub filter: Option<&'static str>,
    /// Every normal request is sent to a login page.
    pub login_wall: bool,
    pub not_vulnerable: bool,
    pub leak: Leak,
    /// The server does not answer to the check for full names.
    pub no_exact: bool,
    /// Folders that only open with `::$INDEX_ALLOCATION`, as IIS does for `bin`.
    pub protected: Vec<&'static str>,
    /// Short names answer only to the other wildcards.
    pub no_star: bool,
}

/// How the server gives short names away.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum Leak {
    #[default]
    Options,
    Trace,
    GetStatus,
    GetText,
}

/// Short names of all entries in a folder, in the order Windows would give them.
fn listing(site: &Site, folder: &str) -> Vec<(String, String, bool)> {
    let mut out: Vec<(String, String, bool)> = vec![];
    for e in &site.entries {
        let is_dir = e.ends_with('/');
        let p = e.trim_end_matches('/');
        let Some(i) = p.rfind('/') else { continue };
        if !p[..=i].eq_ignore_ascii_case(folder) {
            continue;
        }
        let long = &p[i + 1..];
        let f = short_form(long);
        let dot = if f.ext.is_empty() { String::new() } else { format!(".{}", f.ext) };
        let base: String = f.base.chars().take(6).collect();
        let short = if !f.has_tilde {
            long.to_uppercase()
        } else {
            (1..=4)
                .map(|n| format!("{base}~{n}{dot}"))
                .find(|s| !out.iter().any(|o| &o.1 == s))
                .unwrap_or_else(|| format!("{}{}~1{dot}", &base[..2], checksum(long)))
        };
        out.push((long.to_string(), short, is_dir));
    }
    out
}

/// `?` matches one character or nothing at the end, `.` before `*` may match the end (as in Windows).
fn matches(p: &[u8], n: &[u8]) -> bool {
    match (p.first(), n.first()) {
        (None, None) => true,
        (Some(b'*'), _) => matches(&p[1..], n) || (!n.is_empty() && matches(p, &n[1..])),
        (Some(b'?'), Some(b'.')) | (Some(b'?'), None) => matches(&p[1..], n),
        (Some(b'?'), Some(_)) => matches(&p[1..], &n[1..]),
        (Some(b'.'), None) if p.get(1) == Some(&b'*') => matches(&p[1..], n),
        (Some(a), Some(b)) if a == b => matches(&p[1..], &n[1..]),
        _ => false,
    }
}

const ALLOC: &str = "::$INDEX_ALLOCATION";

fn exists(site: &Site, path: &str) -> bool {
    let below = format!("{path}/").to_lowercase();
    site.entries.iter().any(|e| e.trim_end_matches('/').eq_ignore_ascii_case(path) || e.to_lowercase().starts_with(&below))
}

/// The answers of a real IIS 10 (measured in the lab, see lab/).
fn answer(site: &Site, method: &str, raw: &str) -> (u16, String) {
    let none = (400, String::new());
    let mut path = raw.replace("%3F", "?").replace("%20", " ");
    if site.protected.iter().any(|p| path.starts_with(p)) {
        return (404, String::new());
    }
    for tail in ["/~1.rem", "/~1/.rem", "/a.aspx", "/.aspx", "/", ""] {
        let Some(full) = path.strip_suffix(tail).filter(|p| p.contains('~') || tail.contains('~')) else { continue };
        if site.not_vulnerable {
            break;
        }
        let answer = |hit: bool| match site.leak {
            Leak::Options if method == "OPTIONS" => (if hit { 404 } else { 200 }, String::new()),
            Leak::Trace if method == "TRACE" => (if hit { 404 } else { 501 }, String::new()),
            Leak::GetStatus if method == "GET" && tail == "/.aspx" => (if hit { 404 } else { 400 }, String::new()),
            Leak::GetText if method == "GET" && tail == "/.aspx" => {
                (404, if hit { "text:File or directory not found." } else { "text:Bad Request, error 57." }.into())
            }
            _ => none.clone(),
        };
        let (folder, name) = full.split_at(full.rfind('/').unwrap() + 1);
        let folder = folder.replace(ALLOC, "");
        if let Some(name) = name.strip_suffix("::$DATA") {
            return if tail.contains('~') && !site.no_exact { answer(exists(site, &format!("{folder}{name}"))) } else { answer(false) };
        }
        if let Some(name) = name.strip_suffix(ALLOC) {
            let file = site.entries.iter().any(|e| e.eq_ignore_ascii_case(&format!("{folder}{name}")));
            return answer(file && !site.no_exact);
        }
        if site.no_star && name.contains('*') {
            return answer(false);
        }
        let pattern = name.replace("%3C", "*").replace("%3E", "?").to_uppercase();
        return answer(listing(site, &folder).iter().any(|(long, short, _)| {
            matches(pattern.as_bytes(), short.as_bytes())
                || (long.contains('~') && matches(pattern.as_bytes(), long.to_uppercase().as_bytes()))
        }));
    }
    path = path.replace(ALLOC, "");
    if site.login_wall {
        return (302, "/login".into());
    }
    if site.down.iter().any(|d| path.trim_end_matches('/').eq_ignore_ascii_case(d)) {
        return (503, String::new());
    }
    if site.filter.is_some_and(|f| path.contains(f)) {
        return (403, String::new());
    }
    if site.entries.iter().any(|e| e.eq_ignore_ascii_case(&path)) {
        return (if path.ends_with('/') { 403 } else { 200 }, String::new());
    }
    if site.entries.iter().any(|e| e.eq_ignore_ascii_case(&format!("{path}/"))) {
        return (301, format!("{path}/"));
    }
    (404, String::new())
}

pub type Log = Arc<Mutex<Vec<(String, String)>>>;

/// Starts the server and gives back its address and all requests it gets.
pub fn serve(site: Site) -> (String, Log) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", l.local_addr().unwrap());
    let log: Log = Arc::default();
    let shared = log.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            let (site, log) = (site.clone(), shared.clone());
            std::thread::spawn(move || {
                let mut r = BufReader::new(s.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    loop {
                        let mut h = String::new();
                        if r.read_line(&mut h).unwrap_or(0) <= 2 {
                            break;
                        }
                    }
                    let mut w = line.split(' ');
                    let (m, p) = (w.next().unwrap().to_string(), w.next().unwrap().to_string());
                    let n = {
                        let mut g = log.lock().unwrap();
                        g.push((m.clone(), p.clone()));
                        g.len()
                    };
                    let (code, loc) = if site.die_after.is_some_and(|d| n > d) { (503, String::new()) } else { answer(&site, &m, &p) };
                    let (body, loc) = match loc.strip_prefix("text:") {
                        Some(t) => (format!("{t} {p}"), String::new()),
                        None => (String::new(), loc),
                    };
                    let loc = if loc.is_empty() { loc } else { format!("Location: {loc}\r\n") };
                    if s.write_all(format!("HTTP/1.1 {code} X\r\n{loc}Content-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).is_err() {
                        return;
                    }
                }
            });
        }
    });
    (origin, log)
}
