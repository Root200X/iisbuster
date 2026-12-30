//! Writes result.json (for tools) and report.md (steps anyone can repeat with curl).
use crate::oracle::Oracle;
use crate::scan::Outcome;
use std::fmt::Write as _;
use std::path::Path;

pub struct About<'a> {
    pub url: &'a str,
    pub started: String,
    pub ended: String,
    pub requests: u64,
    pub replayed: u64,
}

pub fn write(dir: &Path, about: &About, out: &Outcome) -> Result<(), String> {
    let json = serde_json::json!({
        "tool": concat!("iisbuster ", env!("CARGO_PKG_VERSION")), "url": about.url, "started": about.started,
        "ended": about.ended, "requests": about.requests, "replayed": about.replayed, "result": out,
    });
    let save = |name: &str, text: String| std::fs::write(dir.join(name), text).map_err(|e| format!("cannot write {name}: {e}"));
    save("result.json", serde_json::to_string_pretty(&json).map_err(|e| e.to_string())?)?;
    save("report.md", markdown(about, out))
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn curl(origin: &str, method: &str, path: &str) -> String {
    let how = if method == "HEAD" { "-I".to_string() } else { format!("-X {method}") };
    let k = if origin.starts_with("https") { "-k " } else { "" };
    format!("curl {k}-g -s -o /dev/null -w '%{{http_code}}\\n' {how} {}", quote(&format!("{origin}{path}")))
}

fn trail(o: &Oracle, base: &str, number: u32) -> String {
    let letters: Vec<char> = base.chars().collect();
    (1..=letters.len()).map(|n| {
        let p: String = letters[..n].iter().collect();
        format!("`{p}*~{number}*` = {}", o.hit_status())
    }).collect::<Vec<_>>().join(", ")
}

pub fn markdown(about: &About, out: &Outcome) -> String {
    let origin = about.url.splitn(4, '/').take(3).collect::<Vec<_>>().join("/");
    let mut s = String::new();
    let _ = writeln!(s, "# IIS short-name scan\n\n- Target: {}\n- Start: {}\n- End: {}\n- Requests sent: {}", about.url, about.started, about.ended, about.requests);
    if about.replayed > 0 {
        let _ = writeln!(s, "- Answers taken from the earlier run or asked twice: {}", about.replayed);
    }
    if let Some(e) = &out.stopped {
        let _ = writeln!(s, "- **Not finished:** {e}");
    }
    if !out.not_scanned.is_empty() {
        let _ = writeln!(s, "- Folders not scanned: {}", out.not_scanned.join(", "));
    }
    for f in &out.folders {
        let _ = writeln!(s, "\n## {}{}\n", origin, f.path);
        let Some(o) = &f.check else {
            s.push_str("No difference was seen: the folder is not vulnerable or has no short names.\n");
            continue;
        };
        let _ = writeln!(s, "**Vulnerable.** The server answers {} when a short name exists and {} when it does not.\n\n```bash\n{}   # {}\n{}   # {}\n```\n",
            o.hit_status(), o.miss_status(),
            curl(&origin, &o.method, &o.path("*~1*")), o.hit_status(),
            curl(&origin, &o.method, &o.path(&o.control)), o.miss_status());
        if o.odd_total > 0 {
            let _ = writeln!(s, "{} answer(s) were neither of the two and were counted as \"does not exist\".\n", o.odd_total);
        }
        if f.groups.is_empty() {
            continue;
        }
        s.push_str("| Short name | Full name | Proof |\n|---|---|---|\n");
        for g in &f.groups {
            for n in &g.full {
                let _ = writeln!(s, "| `{}` | `{}` | {} (made-up name: {}){} |", g.text(), n.name, n.proof.status, n.proof.control_status,
                    if n.proof.down { ", application is down" } else { "" });
            }
            if g.open() {
                let _ = writeln!(s, "| `{}` | not resolved ({} open) | {} guesses tried{} |", g.text(), g.shorts.len() - g.full.len(), g.tried,
                    if g.hidden() { ", IIS hides this file type" } else { "" });
            }
        }
        for g in &f.groups {
            let first = &g.shorts[0];
            let _ = writeln!(s, "\n### {}\n\n**Letters read one by one:** {}", g.text(), trail(o, &first.base, first.number));
            let ext = if first.ext.is_empty() { "*".into() } else { format!(".{}*", first.ext) };
            let _ = writeln!(s, "\n```bash\n{}   # {}\n```", curl(&origin, &o.method, &o.path(&format!("{}{}~{}{ext}", first.base,
                if first.complete { "" } else { "*" }, first.number))), o.hit_status());
            for n in &g.full {
                let _ = writeln!(s, "\n**Full name `{}`:** guess {} ({}): {}\n\n```bash\n{}   # {}\n{}   # {}, made-up name\n```", n.name, n.guess_number, n.level, n.why,
                    curl(&origin, &n.proof.method, &n.proof.path), n.proof.status,
                    curl(&origin, &n.proof.method, &n.proof.control_path), n.proof.control_status);
            }
            if !g.possible.is_empty() {
                let _ = writeln!(s, "\nPossible names, **not confirmed** (the server does not show whether they exist): {}", g.possible.iter().take(10).map(|x| format!("`{}`", x.name)).collect::<Vec<_>>().join(", "));
            }
        }
    }
    s.push_str("\n## Notes\n\n- A confirmed full name exists and fits the visible letters. If several names share the same letters, the number (~1, ~2) does not show which is which.\n- Fix: turn off 8.3 names on the web server's drive (`fsutil 8dot3name set`), then move the web folder off the drive and back, because existing short names stay until the files are created again.\n- Every request with its time is in `requests.jsonl`.\n\nCrafted by ROOT200X\n");
    s
}
