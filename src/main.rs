use clap::Parser;
use iisbuster::{guess::Lists, http, report, scan};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Finds IIS short file names (the ~1 names) and works out the full names.
///
/// Only test sites you are allowed to test.
#[derive(Parser)]
#[command(version, long_version = concat!(env!("CARGO_PKG_VERSION"), "\nCrafted by ROOT200X"), after_help = "Example:\n  iisbuster https://target/app/ --learn ./leaked_files\n\nCrafted by ROOT200X")]
struct Args {
    /// Folder to scan, for example https://target/app/
    url: String,

    /// Only check whether the folder is vulnerable
    #[arg(long, help_heading = "Finding")]
    check: bool,
    /// First letters of the short names to look for, for example WS
    #[arg(short, long, default_value = "", help_heading = "Finding")]
    start: String,
    /// Levels of found folders to scan as well (0 = only the given folder)
    #[arg(short, long, default_value_t = 1, help_heading = "Finding")]
    depth: u32,
    /// Try every known request form for the check. Needs up to 1,000 requests when nothing is found
    #[arg(long, help_heading = "Finding")]
    thorough: bool,
    /// Request type for the check, instead of OPTIONS, DEBUG, TRACE, GET and HEAD (can be repeated)
    #[arg(long, value_name = "METHOD", value_parser = ["OPTIONS", "DEBUG", "TRACE", "GET", "HEAD", "POST"], ignore_case = true, help_heading = "Finding")]
    method: Vec<String>,
    /// Also look for special characters such as ( & '
    #[arg(long, help_heading = "Finding")]
    special: bool,
    /// Do not scan inside this folder (can be repeated)
    #[arg(long, value_name = "NAME", help_heading = "Finding")]
    skip: Vec<String>,

    /// File or folder to learn words from, for example leaked files (can be repeated)
    #[arg(short, long, value_name = "PATH", help_heading = "Guessing")]
    learn: Vec<PathBuf>,
    /// Extra list of names, one per line (can be repeated)
    #[arg(short, long, value_name = "FILE", help_heading = "Guessing")]
    wordlist: Vec<PathBuf>,
    /// Folder with your own names.txt, prefixes.txt, endings.txt and extensions.txt
    #[arg(long, value_name = "DIR", help_heading = "Guessing")]
    words: Option<PathBuf>,
    /// Most guesses for one short name
    #[arg(short, long, default_value_t = 500, help_heading = "Guessing")]
    guesses: usize,
    /// Names without a ~1 name to ask for, such as bin or users.txt (0 = none)
    #[arg(long, value_name = "NUMBER", default_value_t = 150, help_heading = "Guessing")]
    plain: usize,
    /// Pages of the site to learn words from (0 = none)
    #[arg(long, default_value_t = 10, help_heading = "Guessing")]
    pages: usize,
    /// Only list likely names, send no guesses
    #[arg(long, help_heading = "Guessing")]
    no_confirm: bool,
    /// Program that gets the open names as text and answers with more guesses, for example "ollama run llama3.2"
    #[arg(long, value_name = "COMMAND", help_heading = "Guessing")]
    ai: Option<String>,
    /// Do not ask before text is passed to the AI program
    #[arg(long, requires = "ai", help_heading = "Guessing")]
    ai_yes: bool,

    /// Most requests per second
    #[arg(short, long, default_value_t = 5.0, help_heading = "Requests")]
    rate: f64,
    /// Requests at the same time (0 = as many as the rate needs, 1 to 20)
    #[arg(long, default_value_t = 0, value_parser = clap::value_parser!(u8).range(0..=20), help_heading = "Requests")]
    threads: u8,
    /// Stop after this many requests
    #[arg(long, default_value_t = 20000, help_heading = "Requests")]
    max_requests: u64,
    /// Seconds to wait for an answer
    #[arg(long, default_value_t = 15, help_heading = "Requests")]
    timeout: u64,
    /// Extra header, for example "Cookie: a=b" (can be repeated; values are not saved)
    #[arg(short = 'H', long, value_name = "HEADER", help_heading = "Requests")]
    header: Vec<String>,
    /// Send everything through a proxy such as Burp: http://127.0.0.1:8080
    #[arg(long, value_name = "URL", help_heading = "Requests")]
    proxy: Option<String>,
    /// Accept certificates that are not valid
    #[arg(short = 'k', long, help_heading = "Requests")]
    insecure: bool,
    #[arg(long, default_value = concat!("iisbuster/", env!("CARGO_PKG_VERSION")), help_heading = "Requests")]
    user_agent: String,

    /// Folder for the results
    #[arg(short, long, value_name = "DIR", help_heading = "Results")]
    output: Option<PathBuf>,
    /// Continue a stopped scan: give its results folder and the same options as before
    #[arg(long, value_name = "DIR", conflicts_with = "output", help_heading = "Results")]
    resume: Option<PathBuf>,
}

struct Terminal {
    live: bool,
    open: bool,
}

impl scan::Screen for Terminal {
    fn line(&mut self, text: &str) {
        self.clear();
        println!("{text}");
    }
    fn progress(&mut self, text: &str) {
        if self.live {
            let t: String = text.chars().take(100).collect();
            eprint!("\r\x1b[2K    {t}");
            let _ = std::io::stderr().flush();
            self.open = true;
        }
    }
}

impl Terminal {
    fn clear(&mut self) {
        if self.open {
            eprint!("\r\x1b[2K");
            let _ = std::io::stderr().flush();
            self.open = false;
        }
    }
}

/// Splits the address into https://host and a folder path that ends with /.
fn split_url(url: &str) -> Result<(String, String), String> {
    let (scheme, rest) = url.split_once("://").ok_or("the address must start with http:// or https://")?;
    let scheme = scheme.to_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err("only http:// and https:// work".into());
    }
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    if host.is_empty() || host.starts_with(':') || host.contains(['*', '@', ',', ' ']) {
        return Err("give exactly one host".into());
    }
    // https://host/app/default.aspx means the folder /app/
    let last = path.rsplit('/').next().unwrap_or("");
    let folder = if last.contains('.') { &path[..path.len() - last.len()] } else { path };
    let folder = folder.trim_matches('/');
    Ok((format!("{scheme}://{host}"), if folder.is_empty() { "/".into() } else { format!("/{folder}/") }))
}

/// The saved start number makes a resumed scan ask the same questions, so the log can answer them.
fn seed(dir: &Path, url: &str, resume: bool) -> Result<u64, String> {
    let file = dir.join("scan.json");
    if resume {
        let s = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let v: serde_json::Value = serde_json::from_str(&s).map_err(|e| e.to_string())?;
        if v["url"] != url {
            return Err(format!("that folder belongs to a scan of {}", v["url"]));
        }
        return v["seed"].as_u64().ok_or_else(|| "scan.json is damaged".into());
    }
    if file.exists() {
        return Err(format!("{} already holds a scan. Use --resume or another folder", dir.display()));
    }
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64) | 1;
    std::fs::write(&file, serde_json::json!({ "url": url, "seed": seed }).to_string()).map_err(|e| e.to_string())?;
    Ok(seed)
}

fn real_main() -> Result<bool, String> {
    let a = Args::parse();
    if !(a.rate > 0.0 && a.rate <= 200.0) {
        return Err("--rate must be above 0 and at most 200".into());
    }
    let (origin, folder) = split_url(&a.url)?;
    let url = format!("{origin}{folder}");
    let headers = a
        .header
        .iter()
        .map(|h| h.split_once(':').map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).ok_or(format!("header without a colon: {h}")))
        .collect::<Result<Vec<_>, _>>()?;
    if let Some(p) = a.learn.iter().find(|p| !p.exists()) {
        return Err(format!("--learn: {} does not exist", p.display()));
    }
    let lists = Lists::load(a.words.as_deref(), &a.wordlist)?;
    let now = chrono::Local::now();
    let host: String = origin
        .split("://")
        .nth(1)
        .unwrap_or("")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' })
        .collect();
    let dir = a
        .resume
        .clone()
        .or(a.output.clone())
        .unwrap_or_else(|| PathBuf::from("iisbuster-results").join(format!("{host}_{}", now.format("%Y-%m-%d_%H%M%S"))));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let seed = seed(&dir, &url, a.resume.is_some())?;

    println!("iisbuster {}  -  Crafted by ROOT200X", env!("CARGO_PKG_VERSION"));
    println!("[*] {} request(s) per second, at most {}. Results: {}", a.rate, a.max_requests, dir.display());
    let client = http::Client::new(
        http::Options {
            origin,
            rate: a.rate,
            threads: a.threads.into(),
            timeout: a.timeout,
            max_requests: a.max_requests,
            headers,
            proxy: a.proxy,
            insecure: a.insecure,
            user_agent: a.user_agent,
        },
        &dir.join("requests.jsonl"),
    )
    .map_err(|e| e.to_string())?;
    let methods = if a.method.is_empty() {
        iisbuster::oracle::METHODS.map(String::from).to_vec()
    } else {
        a.method.iter().map(|m| m.to_uppercase()).collect()
    };
    let set = scan::Settings {
        folder,
        start: a.start,
        methods,
        special: a.special,
        thorough: a.thorough,
        depth: a.depth,
        guesses: a.guesses,
        plain: a.plain,
        confirm: !a.no_confirm,
        check_only: a.check,
        pages: a.pages,
        learn: a.learn,
        skip: a.skip,
        ai: a.ai,
        ai_yes: a.ai_yes,
    };
    let mut screen = Terminal { live: std::io::stderr().is_terminal(), open: false };
    let out = scan::run(&client, seed, &set, &lists, &mut screen);
    screen.clear();
    let time = |t: chrono::DateTime<chrono::Local>| t.format("%Y-%m-%d %H:%M:%S %:z").to_string();
    report::write(
        &dir,
        &report::About {
            url: &url,
            started: time(now),
            ended: time(chrono::Local::now()),
            requests: client.sent(),
            replayed: client.replayed(),
        },
        &out,
    )?;

    let groups: Vec<_> = out.folders.iter().flat_map(|f| &f.groups).collect();
    println!(
        "\n[*] {} short name(s), {} of their full names confirmed, {} other name(s), {} requests",
        groups.iter().map(|g| g.shorts.len()).sum::<usize>(),
        groups.iter().map(|g| g.full.len()).sum::<usize>(),
        out.folders.iter().map(|f| f.plain.len()).sum::<usize>(),
        client.sent()
    );
    if let Some(e) = &out.stopped {
        println!("[!] Not finished: {e}\n    Continue later with: --resume \"{}\"", dir.display());
    }
    println!("[*] Report: {}", dir.join("report.md").display());
    Ok(out.stopped.is_none())
}

fn main() -> ExitCode {
    match real_main() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(2),
        Err(e) => {
            eprintln!("Error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::split_url;
    #[test]
    fn addresses() {
        let ok = |u: &str| split_url(u).unwrap();
        assert_eq!(ok("https://a.test/x/default.aspx?q=1"), ("https://a.test".into(), "/x/".into()));
        assert_eq!(ok("http://a.test:8080"), ("http://a.test:8080".into(), "/".into()));
        assert_eq!(ok("https://a.test/x/y"), ("https://a.test".into(), "/x/y/".into()));
        assert!(split_url("a.test/x").is_err() && split_url("https://*.test/").is_err() && split_url("http://:80/").is_err());
    }
}
