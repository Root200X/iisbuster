//! Runs whole scans against a small fake IIS on this computer.
use iisbuster::guess::Lists;
use iisbuster::http::{Client, Options};
use iisbuster::scan::{self, Outcome, Screen, Settings};
use iisbuster::shortname::{checksum, short_form};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct Site {
    /// Paths; folders end with `/`.
    entries: Vec<&'static str>,
    down: Vec<&'static str>,
    /// Requests after which everything answers 503.
    die_after: Option<usize>,
    /// Names containing this word get 403, existing or not.
    filter: Option<&'static str>,
    /// Every normal request is sent to a login page.
    login_wall: bool,
    not_vulnerable: bool,
    leak: Leak,
}

/// How the server gives short names away.
#[derive(Clone, Copy, Default, PartialEq)]
enum Leak { #[default] Options, GetStatus, GetText }

/// Short names of all entries in a folder, in the order Windows would give them.
fn listing(site: &Site, folder: &str) -> Vec<(String, String, bool)> {
    let mut out: Vec<(String, String, bool)> = vec![];
    for e in &site.entries {
        let is_dir = e.ends_with('/');
        let p = e.trim_end_matches('/');
        let Some(i) = p.rfind('/') else { continue };
        if !p[..=i].eq_ignore_ascii_case(folder) { continue }
        let long = &p[i + 1..];
        let f = short_form(long);
        let dot = if f.ext.is_empty() { String::new() } else { format!(".{}", f.ext) };
        let base: String = f.base.chars().take(6).collect();
        let short = if !f.has_tilde { long.to_uppercase() } else {
            (1..=4).map(|n| format!("{base}~{n}{dot}")).find(|s| !out.iter().any(|o| &o.1 == s))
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

fn answer(site: &Site, method: &str, raw: &str) -> (u16, String) {
    let hidden = (400, String::new());
    let path = raw.replace("%3F", "?").replace("%20", " ");
    if path.contains('~') && !site.not_vulnerable {
        let (folder, rest) = path.split_at(path[..path.find('~').unwrap()].rfind('/').unwrap() + 1);
        let (pattern, tail) = rest.split_once('/').unwrap_or((rest, ""));
        let hit = listing(site, folder).iter().any(|(_, s, _)| matches(pattern.to_uppercase().as_bytes(), s.as_bytes()));
        return match site.leak {
            Leak::Options if method == "OPTIONS" && tail == "a.aspx" => (if hit { 404 } else { 200 }, String::new()),
            Leak::GetStatus if method == "GET" && tail == ".aspx" => (if hit { 404 } else { 400 }, String::new()),
            Leak::GetText if method == "GET" && tail == ".aspx" => (404, if hit { "text:File or directory not found." } else { "text:Bad Request, error 57." }.into()),
            _ => hidden,
        };
    }
    if site.login_wall { return (302, "/login".into()) }
    if site.down.iter().any(|d| path.trim_end_matches('/').eq_ignore_ascii_case(d)) { return (503, String::new()) }
    if site.filter.is_some_and(|f| path.contains(f)) { return (403, String::new()) }
    if site.entries.iter().any(|e| e.eq_ignore_ascii_case(&path)) { return (if path.ends_with('/') { 403 } else { 200 }, String::new()) }
    if site.entries.iter().any(|e| e.eq_ignore_ascii_case(&format!("{path}/"))) { return (301, format!("{path}/")) }
    (404, String::new())
}

type Log = Arc<Mutex<Vec<(String, String)>>>;

fn serve(site: Site) -> (String, Log) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", l.local_addr().unwrap());
    let log: Log = Arc::default();
    let shared = log.clone();
    std::thread::spawn(move || for s in l.incoming() {
        let Ok(mut s) = s else { continue };
        let (site, log) = (site.clone(), shared.clone());
        std::thread::spawn(move || {
            let mut r = BufReader::new(s.try_clone().unwrap());
            loop {
                let mut line = String::new();
                if r.read_line(&mut line).unwrap_or(0) == 0 { return }
                loop { let mut h = String::new(); if r.read_line(&mut h).unwrap_or(0) <= 2 { break } }
                let mut w = line.split(' ');
                let (m, p) = (w.next().unwrap().to_string(), w.next().unwrap().to_string());
                let n = { let mut g = log.lock().unwrap(); g.push((m.clone(), p.clone())); g.len() };
                let (code, loc) = if site.die_after.is_some_and(|d| n > d) { (503, String::new()) } else { answer(&site, &m, &p) };
                let (body, loc) = match loc.strip_prefix("text:") { Some(t) => (format!("{t} {p}"), String::new()), None => (String::new(), loc) };
                let loc = if loc.is_empty() { loc } else { format!("Location: {loc}\r\n") };
                if s.write_all(format!("HTTP/1.1 {code} X\r\n{loc}Content-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).is_err() { return }
            }
        });
    });
    (origin, log)
}

struct Quiet;
impl Screen for Quiet {
    fn line(&mut self, t: &str) { println!("{t}") }
    fn progress(&mut self, _: &str) {}
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("iisbuster-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn settings(folder: &str) -> Settings {
    Settings { folder: folder.into(), start: String::new(), number: 1, methods: iisbuster::oracle::METHODS.map(String::from).to_vec(), special: false, depth: 0, guesses: 300, confirm: true,
        check_only: false, pages: 0, learn: vec![], skip: vec![], ai: None, ai_yes: false }
}

fn go(origin: &str, set: &Settings, dir: &Path) -> (Outcome, u64) {
    let mut c = Client::new(Options { origin: origin.into(), rate: 5000.0, timeout: 5, max_requests: 20000, headers: vec![], proxy: None,
        insecure: false, user_agent: "test".into() }, &dir.join("requests.jsonl")).unwrap();
    let out = scan::run(&mut c, 42, set, &Lists::load(None, &[]).unwrap(), &mut Quiet);
    (out, c.sent)
}

fn shorts(o: &Outcome, i: usize) -> Vec<String> {
    let mut v: Vec<String> = o.folders[i].groups.iter().flat_map(|g| g.shorts.iter().map(|s| s.text())).collect();
    v.sort();
    v
}
fn full(o: &Outcome) -> Vec<String> {
    let mut v: Vec<String> = o.folders.iter().flat_map(|f| f.groups.iter().flat_map(|g| g.full.iter().map(|n| n.name.to_lowercase()))).collect();
    v.sort();
    v
}

fn client_like() -> Site {
    Site { entries: vec!["/reports/krvoreports/", "/reports/krvoreports/customerreports/", "/reports/krvoreports/customerreports/krvocustomerreports/",
        "/reports/krvoreports/customerreports/krvocustomerreports.zip", "/reports/wsalpinecustomerreports/", "/reports/horizon/", "/reports/qx7zkkwplm/"], ..Default::default() }
}

#[test]
fn finds_names_like_the_manual_work() {
    let (origin, log) = serve(client_like());
    let leak = temp("leak");
    std::fs::write(leak.join("Web.config"), "<configuration>\n<add key=\"DataFolder\" value=\"AlpineCustomerReports\" />\n<add key=\"DbPassword\" value=\"WsAlpiSecret99\"/>").unwrap();
    let mut set = settings("/reports/");
    set.depth = 2;
    set.learn = vec![leak];
    let (o, _) = go(&origin, &set, &temp("manual"));
    assert_eq!(o.stopped, None);
    assert_eq!(shorts(&o, 0), ["KRVORE~1", "QX7ZKK~1", "WSALPI~1"]);
    assert_eq!(full(&o), ["customerreports", "krvocustomerreports", "krvocustomerreports.zip", "krvoreports", "wsalpinecustomerreports"]);
    let d = o.folders[0].groups.iter().find(|g| g.shorts[0].base == "WSALPI").unwrap();
    assert!(d.full[0].why.contains("Web.config:2"), "{}", d.full[0].why);
    let log = log.lock().unwrap();
    assert!(log.iter().all(|(m, _)| ["OPTIONS", "GET", "HEAD"].contains(&m.as_str())));
    assert!(log.iter().all(|(_, p)| !p.contains("WsAlpiSecret") && p.starts_with("/reports")), "secret or other folder requested");
}

#[test]
fn reads_endings_numbers_and_hashes() {
    let (origin, _) = serve(Site { entries: vec!["/a/Customer Report 1.txt", "/a/Customer Report 2.txt", "/a/Customer Report 3.txt", "/a/Customer Report 4.txt",
        "/a/Customer Report 5.txt", "/a/index.html", "/a/scripts.css.min.js", "/a/longfolder/", "/a/longfolder.config", "/a/plain.asp", "/a/abc.html"], ..Default::default() });
    let mut set = settings("/a/");
    set.confirm = false;
    let (o, _) = go(&origin, &set, &temp("ends"));
    assert_eq!(shorts(&o, 0), ["ABC~1.HTM", "CUB87E~1.TXT", "CUSTOM~1.TXT", "CUSTOM~2.TXT", "CUSTOM~3.TXT", "CUSTOM~4.TXT", "INDEX~1.HTM", "LONGFO~1", "LONGFO~1.CON", "SCRIPT~1.JS"]);
}

#[test]
fn start_letters_limit_the_search() {
    let (origin, _) = serve(client_like());
    let mut set = settings("/reports/");
    set.start = "ws".into();
    set.confirm = false;
    let (o, sent) = go(&origin, &set, &temp("start"));
    assert_eq!(shorts(&o, 0), ["WSALPI~1"]);
    assert!(sent < 150, "{sent} requests");
}

#[test]
fn stops_at_once_when_the_server_goes_down_and_can_continue() {
    let mut site = client_like();
    site.die_after = Some(120);
    let (origin, log) = serve(site);
    let dir = temp("resume");
    let set = settings("/reports/");
    let (o, sent) = go(&origin, &set, &dir);
    assert!(o.stopped.unwrap().contains("503"));
    assert_eq!((sent, log.lock().unwrap().len()), (121, 121), "no request may follow the first 503");

    // A server on another port stands for the same server after it came back.
    let (origin, _) = serve(client_like());
    let (o, second) = go(&origin, &set, &dir);
    let (_, fresh) = go(&origin, &set, &temp("fresh"));
    assert_eq!(o.stopped, None);
    assert_eq!(shorts(&o, 0).len(), 3);
    assert!(second + 100 < fresh, "resume sent {second}, a new scan {fresh}");
}

#[test]
fn one_dead_application_does_not_stop_the_scan() {
    let mut site = client_like();
    site.down = vec!["/reports/krvoreports"];
    let (origin, _) = serve(site);
    let mut set = settings("/reports/");
    set.depth = 1;
    let (o, _) = go(&origin, &set, &temp("dead"));
    assert_eq!(o.stopped, None);
    let g = o.folders[0].groups.iter().find(|g| g.shorts[0].base == "KRVORE").unwrap();
    assert!(g.full[0].proof.down && g.full[0].name == "krvoreports");
    assert!(o.folders.iter().all(|f| !f.path.contains("krvoreports")), "must not scan inside a dead application");
}

#[test]
fn filters_and_login_walls_give_no_false_names() {
    let (origin, _) = serve(Site { entries: vec!["/a/backupqzxkw/"], filter: Some("backup"), ..Default::default() });
    let (o, _) = go(&origin, &settings("/a/"), &temp("filter"));
    assert_eq!((shorts(&o, 0), full(&o).len()), (vec!["BACKUP~1".to_string()], 0));
    let (origin, _) = serve(Site { entries: vec!["/a/qx7zkkwplm/", "/a/customzzzqq/"], ..Default::default() });
    let (r, _) = go(&origin, &settings("/a/"), &temp("rejected"));
    assert!(r.folders[0].groups.iter().all(|g| g.possible.is_empty() && g.open()), "names the server rejected must not be shown");
    let (origin, _) = serve(Site { login_wall: true, ..client_like() });
    let (o, _) = go(&origin, &settings("/reports/"), &temp("wall"));
    assert_eq!((shorts(&o, 0).len(), full(&o).len()), (3, 0));
    assert!(o.folders[0].groups.iter().any(|g| !g.possible.is_empty()), "names behind a login page stay possible");
}

#[test]
fn other_servers_leak_through_get() {
    for (leak, name) in [(Leak::GetStatus, "getstatus"), (Leak::GetText, "gettext")] {
        let (origin, _) = serve(Site { leak, ..client_like() });
        let mut set = settings("/reports/");
        set.confirm = false;
        let (o, _) = go(&origin, &set, &temp(name));
        assert_eq!(shorts(&o, 0), ["KRVORE~1", "QX7ZKK~1", "WSALPI~1"], "{name}");
        assert_eq!(o.folders[0].check.as_ref().unwrap().method, "GET");
    }
}

#[test]
fn a_hash_name_explains_its_numbered_neighbours() {
    let (origin, _) = serve(Site { entries: vec!["/a/Customer Report 1.txt", "/a/Customer Report 2.txt", "/a/Customer Report 3.txt",
        "/a/Customer Report 4.txt", "/a/Customer Report 5.txt"], ..Default::default() });
    let (o, _) = go(&origin, &settings("/a/"), &temp("hash"));
    let names = |base: &str| { let mut v: Vec<_> = o.folders[0].groups.iter().find(|g| g.shorts[0].base == base).unwrap().full.iter().map(|f| f.name.clone()).collect(); v.sort(); v };
    assert_eq!(names("CUB87E"), ["Customer Report 5.txt"]);
    assert_eq!(names("CUSTOM"), ["Customer Report 1.txt", "Customer Report 2.txt", "Customer Report 3.txt", "Customer Report 4.txt"]);
}

#[test]
fn an_ai_program_can_add_names() {
    let (origin, log) = serve(Site { entries: vec!["/a/qx7zkkwplm/"], ..Default::default() });
    let mut set = settings("/a/");
    set.ai = Some("echo qx7zkkwplm".into());
    set.ai_yes = true;
    let (o, _) = go(&origin, &set, &temp("ai"));
    assert_eq!(full(&o), ["qx7zkkwplm"]);
    assert_eq!(o.folders[0].groups[0].full[0].level, "AI");
    assert!(log.lock().unwrap().iter().all(|(_, p)| p.starts_with("/a")));
}

#[test]
fn a_fixed_server_is_reported_as_not_vulnerable() {
    let (origin, _) = serve(Site { not_vulnerable: true, ..client_like() });
    let (o, _) = go(&origin, &settings("/reports/"), &temp("fixed"));
    assert!(o.stopped.is_none() && o.folders[0].check.is_none());
}

#[test]
fn report_has_steps_to_repeat() {
    let (origin, _) = serve(client_like());
    let dir = temp("report");
    let (o, sent) = go(&origin, &settings("/reports/"), &dir);
    let url = format!("{origin}/reports/");
    iisbuster::report::write(&dir, &iisbuster::report::About { url: &url, started: "a".into(), ended: "b".into(), requests: sent, replayed: 0 }, &o).unwrap();
    let r = std::fs::read_to_string(dir.join("report.md")).unwrap();
    assert!(r.contains(&format!("curl -g -s -o /dev/null -w '%{{http_code}}\\n' -X OPTIONS '{url}*~1*/a.aspx'")), "{r}");
    assert!(r.contains("| `KRVORE~1` | `krvoreports` | 301 (made-up name: 404) |") && r.contains("Crafted by ROOT200X"));
}
