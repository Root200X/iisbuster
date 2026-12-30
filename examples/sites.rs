//! How many full names does a whole scan find? Give text files with one name per line (folders end with /).
//! cargo run --release --example sites -- tests/sites/*.txt [--missing]
#[path = "../tests/fake_iis/mod.rs"]
#[allow(dead_code)]
mod fake_iis;
use iisbuster::{guess::Lists, http, oracle, scan};

struct Quiet;
impl scan::Screen for Quiet {
    fn line(&mut self, _: &str) {}
    fn progress(&mut self, _: &str) {}
}

fn main() {
    let (options, files): (Vec<String>, Vec<String>) = std::env::args().skip(1).partition(|a| a.starts_with("--"));
    let lists = Lists::load(None, &[]).unwrap();
    lists.model();
    let results: Vec<(usize, usize, u64)> = std::thread::scope(|s| {
        let jobs: Vec<_> = files.iter().map(|f| s.spawn(|| one(f, &lists, options.iter().any(|o| o == "--missing")))).collect();
        jobs.into_iter().map(|j| j.join().unwrap()).collect()
    });
    let sum = results.iter().fold((0, 0, 0), |a, r| (a.0 + r.0, a.1 + r.1, a.2 + r.2));
    println!("all: {} of {} full names, {} requests", sum.0, sum.1, sum.2);
}

fn one(file: &str, lists: &Lists, missing: bool) -> (usize, usize, u64) {
    let text = std::fs::read_to_string(file).unwrap();
    let entries: Vec<&'static str> =
        text.lines().filter(|l| !l.is_empty() && !l.starts_with('#')).map(|l| &*format!("/x/{l}").leak()).collect();
    let (origin, _) = fake_iis::serve(fake_iis::Site { entries, ..Default::default() });
    let dir = std::env::temp_dir().join(format!("iisbuster-sites-{}-{}", std::process::id(), origin.rsplit(':').next().unwrap()));
    std::fs::create_dir_all(&dir).unwrap();
    let client = http::Client::new(
        http::Options {
            origin,
            rate: 50000.0,
            threads: 8,
            timeout: 9,
            max_requests: 100_000,
            headers: vec![],
            proxy: None,
            insecure: false,
            user_agent: "test".into(),
        },
        &dir.join("requests.jsonl"),
    )
    .unwrap();
    let set = scan::Settings {
        folder: "/x/".into(),
        start: String::new(),
        methods: oracle::METHODS.map(String::from).to_vec(),
        special: false,
        thorough: false,
        depth: 0,
        guesses: 500,
        plain: 150,
        confirm: true,
        check_only: false,
        pages: 0,
        learn: vec![],
        skip: vec![],
        ai: None,
        ai_yes: false,
    };
    let out = scan::run(&client, 7, &set, lists, &mut Quiet);
    let _ = std::fs::remove_dir_all(&dir);
    let groups = &out.folders[0].groups;
    let (found, all) = (groups.iter().map(|g| g.full.len()).sum(), groups.iter().map(|g| g.shorts.len()).sum());
    println!(
        "{file}: {found} of {all} full names, {} requests{}",
        client.sent(),
        out.stopped.map_or(String::new(), |e| format!(", stopped: {e}"))
    );
    if missing {
        println!("    open: {}", groups.iter().filter(|g| g.open()).map(|g| g.text()).collect::<Vec<_>>().join("; "));
    }
    (found, all, client.sent())
}
