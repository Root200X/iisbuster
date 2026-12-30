//! Runs whole scans against a small fake IIS on this computer.
mod fake_iis;
use fake_iis::{serve, Leak, Site};
use iisbuster::guess::Lists;
use iisbuster::http::{Client, Options};
use iisbuster::scan::{self, Outcome, Screen, Settings};
use std::path::{Path, PathBuf};

struct Quiet;
impl Screen for Quiet {
    fn line(&mut self, t: &str) {
        println!("{t}")
    }
    fn progress(&mut self, _: &str) {}
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("iisbuster-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn settings(folder: &str) -> Settings {
    Settings {
        folder: folder.into(),
        start: String::new(),
        methods: iisbuster::oracle::METHODS.map(String::from).to_vec(),
        special: false,
        thorough: false,
        depth: 0,
        guesses: 300,
        plain: 0,
        confirm: true,
        check_only: false,
        pages: 0,
        learn: vec![],
        skip: vec![],
        ai: None,
        ai_yes: false,
    }
}

fn go(origin: &str, set: &Settings, dir: &Path) -> (Outcome, u64) {
    go_with(0, origin, set, dir)
}

fn go_with(threads: usize, origin: &str, set: &Settings, dir: &Path) -> (Outcome, u64) {
    let c = Client::new(
        Options {
            origin: origin.into(),
            rate: 20000.0,
            threads,
            timeout: 5,
            max_requests: 20000,
            headers: vec![],
            proxy: None,
            insecure: false,
            user_agent: "test".into(),
        },
        &dir.join("requests.jsonl"),
    )
    .unwrap();
    let out = scan::run(&c, 42, set, &Lists::load(None, &[]).unwrap(), &mut Quiet);
    (out, c.sent())
}

fn shorts(o: &Outcome, i: usize) -> Vec<String> {
    let mut v: Vec<String> = o.folders[i].groups.iter().flat_map(|g| g.shorts.iter().map(|s| s.text())).collect();
    v.sort();
    v
}
fn full(o: &Outcome) -> Vec<String> {
    let mut v: Vec<String> =
        o.folders.iter().flat_map(|f| f.groups.iter().flat_map(|g| g.full.iter().map(|n| n.name.to_lowercase()))).collect();
    v.sort();
    v
}

fn client_like() -> Site {
    Site {
        entries: vec![
            "/reports/krvoreports/",
            "/reports/krvoreports/customerreports/",
            "/reports/krvoreports/customerreports/krvocustomerreports/",
            "/reports/krvoreports/customerreports/krvocustomerreports.zip",
            "/reports/wsalpinecustomerreports/",
            "/reports/horizon/",
            "/reports/qx7zkkwplm/",
        ],
        ..Default::default()
    }
}

#[test]
fn finds_names_like_the_manual_work() {
    let (origin, log) = serve(client_like());
    let leak = temp("leak");
    std::fs::write(
        leak.join("Web.config"),
        "<configuration>\n<add key=\"DataFolder\" value=\"AlpineCustomerReports\" />\n<add key=\"DbPassword\" value=\"WsAlpiSecret99\"/>",
    )
    .unwrap();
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
    assert!(log.iter().all(|(m, _)| ["OPTIONS", "GET", "HEAD", "TRACE", "DEBUG"].contains(&m.as_str())));
    assert!(log.iter().all(|(_, p)| !p.contains("WsAlpiSecret") && p.starts_with("/reports")), "secret or other folder requested");
}

#[test]
fn reads_endings_numbers_and_hashes() {
    let (origin, _) = serve(Site {
        entries: vec![
            "/a/Customer Report 1.txt",
            "/a/Customer Report 2.txt",
            "/a/Customer Report 3.txt",
            "/a/Customer Report 4.txt",
            "/a/Customer Report 5.txt",
            "/a/index.html",
            "/a/scripts.css.min.js",
            "/a/longfolder/",
            "/a/longfolder.config",
            "/a/plain.asp",
            "/a/abc.html",
        ],
        ..Default::default()
    });
    let mut set = settings("/a/");
    set.confirm = false;
    let (o, _) = go(&origin, &set, &temp("ends"));
    assert_eq!(
        shorts(&o, 0),
        [
            "ABC~1.HTM",
            "CUB87E~1.TXT",
            "CUSTOM~1.TXT",
            "CUSTOM~2.TXT",
            "CUSTOM~3.TXT",
            "CUSTOM~4.TXT",
            "INDEX~1.HTM",
            "LONGFO~1",
            "LONGFO~1.CON",
            "SCRIPT~1.JS"
        ]
    );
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
    let (o, sent) = go_with(1, &origin, &set, &dir);
    assert!(o.stopped.unwrap().contains("503"));
    assert_eq!((sent, log.lock().unwrap().len()), (121, 121), "no request may follow the first 503");

    let mut site = client_like();
    site.die_after = Some(120);
    let (many, log) = serve(site);
    let (o, _) = go(&many, &set, &temp("resume-many"));
    assert!(o.stopped.unwrap().contains("503"));
    assert!(log.lock().unwrap().len() <= 140, "only requests that were already on their way may follow");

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
    let (origin, _) = serve(Site { login_wall: true, no_exact: true, ..client_like() });
    let (o, _) = go(&origin, &settings("/reports/"), &temp("wall"));
    assert_eq!((shorts(&o, 0).len(), full(&o).len()), (3, 0));
    assert!(o.folders[0].groups.iter().any(|g| !g.possible.is_empty()), "names behind a login page stay possible");
    let (origin, _) = serve(Site { login_wall: true, ..client_like() });
    let (o, _) = go(&origin, &settings("/reports/"), &temp("wall-exact"));
    assert_eq!(full(&o), ["krvoreports"], "the exact check also works behind a login page");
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
    let (origin, _) = serve(Site {
        entries: vec![
            "/a/Customer Report 1.txt",
            "/a/Customer Report 2.txt",
            "/a/Customer Report 3.txt",
            "/a/Customer Report 4.txt",
            "/a/Customer Report 5.txt",
        ],
        ..Default::default()
    });
    let (o, _) = go(&origin, &settings("/a/"), &temp("hash"));
    let names = |base: &str| {
        let mut v: Vec<_> =
            o.folders[0].groups.iter().find(|g| g.shorts[0].base == base).unwrap().full.iter().map(|f| f.name.clone()).collect();
        v.sort();
        v
    };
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
    iisbuster::report::write(
        &dir,
        &iisbuster::report::About { url: &url, started: "a".into(), ended: "b".into(), requests: sent, replayed: 0 },
        &o,
    )
    .unwrap();
    let r = std::fs::read_to_string(dir.join("report.md")).unwrap();
    assert!(r.contains(&format!("curl -g -s -o /dev/null -w '%{{http_code}}\\n' -X OPTIONS '{url}*~1*/~1.rem'")), "{r}");
    assert!(r.contains("| `KRVORE~1` | `krvoreports/` | 404 (made-up name: 200) |") && r.contains("Crafted by ROOT200X"), "{r}");
}

#[test]
fn hidden_files_and_protected_folders_are_found() {
    let (origin, _) = serve(Site {
        entries: vec![
            "/a/bin/",
            "/a/bin/Newtonsoft.Json.dll",
            "/a/web.config.bak",
            "/a/users.txt",
            "/a/reports/",
            "/a/reports/invoicelist.xlsx",
        ],
        protected: vec!["/a/bin/"],
        ..Default::default()
    });
    let mut set = settings("/a/");
    set.plain = 150;
    set.depth = 1;
    let (o, _) = go(&origin, &set, &temp("hidden"));
    assert_eq!(o.stopped, None);
    assert!(o.folders.iter().all(|f| f.exact));
    let plain: Vec<_> = o.folders[0].plain.iter().map(|f| (f.name.as_str(), f.proof.is_folder)).collect();
    assert!(
        plain.contains(&("bin", true)) && plain.contains(&("users.txt", false)) && plain.contains(&("reports", true)) && plain.len() == 3,
        "{plain:?}"
    );
    assert!(full(&o).contains(&"web.config.bak".to_string()) && full(&o).contains(&"invoicelist.xlsx".to_string()), "{:?}", full(&o));
    let bin = o.folders.iter().find(|f| f.path == "/a/bin/").unwrap();
    assert_eq!(
        (bin.check.as_ref().unwrap().folder.as_str(), shorts(&o, o.folders.iter().position(|f| f.path == "/a/bin/").unwrap())),
        ("/a/bin::$INDEX_ALLOCATION/", vec!["NEWTON~1.DLL".to_string()])
    );
}

#[test]
fn long_names_with_tilde_and_digit_are_read_completely() {
    let (origin, _) = serve(Site { entries: vec!["/a/upload_kzq~31337final_v2.html", "/a/customerlist.aspx"], ..Default::default() });
    let (o, _) = go(&origin, &settings("/a/"), &temp("long"));
    assert_eq!(shorts(&o, 0), ["CUSTOM~1.ASP", "UPLOAD~1.HTM"]);
    let g = o.folders[0].groups.iter().find(|g| g.shorts[0].base == "UPLOAD").unwrap();
    assert_eq!((g.full[0].name.as_str(), g.full[0].level), ("upload_kzq~31337final_v2.html", "read"));
}

#[test]
fn filtered_stars_and_options_are_no_obstacle() {
    for (site, name) in [(Site { no_star: true, ..client_like() }, "nostar"), (Site { leak: Leak::Trace, ..client_like() }, "trace")] {
        let (origin, _) = serve(site);
        let (o, _) = go(&origin, &settings("/reports/"), &temp(name));
        assert_eq!(shorts(&o, 0), ["KRVORE~1", "QX7ZKK~1", "WSALPI~1"], "{name}");
        assert!(o.folders[0].exact, "{name}");
    }
}

#[test]
fn full_names_are_confirmed_without_the_exact_check_too() {
    let mut site = client_like();
    site.no_exact = true;
    let (origin, _) = serve(site);
    let (o, _) = go(&origin, &settings("/reports/"), &temp("noexact"));
    assert!(!o.folders[0].exact);
    let g = o.folders[0].groups.iter().find(|g| g.shorts[0].base == "KRVORE").unwrap();
    assert_eq!((g.full[0].name.as_str(), g.full[0].proof.method.as_str(), g.full[0].proof.status), ("krvoreports", "HEAD", 301));
}
