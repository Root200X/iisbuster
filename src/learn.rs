//! Collects words from the site's pages, from names already found and from files the user gives.
use crate::http::{Ask, Client, Stop};
use regex::Regex;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::Path;

const MAX_FILE: u64 = 20 * 1024 * 1024;
const KNOWN_ENDINGS: &[&str] = &[
    "aspx", "asp", "asmx", "ashx", "ascx", "asax", "svc", "config", "zip", "rar", "7z", "bak", "old", "txt", "log", "xml", "json", "html",
    "htm", "js", "css", "csv", "xls", "xlsx", "doc", "docx", "pdf", "sql", "mdb", "dll", "pdb", "cs", "vb", "master", "rdl", "rpt", "rem",
    "soap", "csproj", "vbproj", "sln", "resx", "cer", "pfx", "exe", "msi", "ini", "php", "cshtml",
];

#[derive(Debug, Clone)]
pub struct Word {
    pub text: String,
    /// Where it was seen first, for the report.
    pub from: String,
    pub times: u32,
    /// Cut out of a longer word, such as CustomerReports from AlpineCustomerReports.
    pub part: bool,
}

pub struct Words {
    list: Vec<Word>,
    /// Folder and name of pages that were opened, so they certainly exist.
    pub real: Vec<(String, String)>,
    index: HashMap<String, usize>,
    token: Regex,
    secrets: Vec<Regex>,
    camel: Regex,
    link: Regex,
}

impl Default for Words {
    fn default() -> Self {
        Self::new()
    }
}

impl Words {
    pub fn new() -> Words {
        let r = |s: &str| Regex::new(s).expect("fixed pattern");
        Words {
            list: vec![],
            real: vec![],
            index: HashMap::new(),
            token: r(r"[A-Za-z0-9_][A-Za-z0-9_\-]*(?:\.[A-Za-z0-9_\-]+)*"),
            // Values that look like passwords or keys must never be sent to the server as a guess.
            secrets: vec![
                r(r#"(?i)(?:key|name)\s*=\s*"[^"]*(?:pass|pwd|secret|token|key|user)[^"]*"\s+(?:value|connectionString)\s*=\s*"[^"]*""#),
                r(
                    r#"(?i)[\w\-]*(?:password|passwd|passphrase|pwd|secret|token|api_?key|accountkey|validationkey|decryptionkey|accesskey|user\s?id|uid|username)["']?\s*[=:]\s*(?:"[^"]*"|'[^']*'|[^\s;,"'<>&]+)"#,
                ),
            ],
            camel: r(r"[A-Z]+[a-z]*|[a-z]+|[0-9]+"),
            link: r(r#"(?i)(?:href|src|action)\s*=\s*["']([^"'#?]+)"#),
        }
    }

    pub fn all(&self) -> &[Word] {
        &self.list
    }

    pub fn add(&mut self, text: &str, from: &str) {
        self.put(text, from, false);
        let stem = text.rsplit_once('.').map_or(text, |(a, _)| a);
        if stem != text {
            self.put(stem, from, false);
        }
        // AlpineCustomerReports also gives CustomerReports, Reports, Alpine and AlpineCustomer.
        let cuts: Vec<usize> = self.camel.find_iter(stem).map(|m| m.start()).filter(|&i| i > 0).collect();
        if cuts.len() < 8 {
            for i in cuts {
                self.put(stem[i..].trim_matches(['_', '-', '.']), from, true);
                self.put(stem[..i].trim_matches(['_', '-', '.']), from, true);
            }
        }
    }

    /// krvoreports minus the common word reports gives krvo.
    pub fn add_remainders(&mut self, common: &[String]) {
        let whole: Vec<Word> = self.list.iter().filter(|w| !w.part).cloned().collect();
        for w in whole {
            let lower = w.text.to_lowercase();
            for c in common.iter().filter(|c| c.len() >= 4) {
                if let Some(rest) = lower.strip_suffix(c.as_str()) {
                    self.put(rest.trim_matches(['_', '-', '.']), &w.from, true);
                }
                if let Some(rest) = lower.strip_prefix(c.as_str()) {
                    self.put(rest.trim_matches(['_', '-', '.']), &w.from, true);
                }
            }
        }
    }

    fn put(&mut self, text: &str, from: &str, part: bool) {
        let digits = text.chars().filter(char::is_ascii_digit).count();
        let letters = text.chars().filter(char::is_ascii_alphabetic).count();
        if !(2..=40).contains(&text.len()) || letters < 2 || digits > 6 {
            return;
        }
        let key = text.to_lowercase();
        if let Some(&i) = self.index.get(&key) {
            let w = &mut self.list[i];
            w.times += 1;
            if w.part && !part {
                *w = Word { text: text.into(), from: from.into(), times: w.times, part };
            }
            return;
        }
        self.index.insert(key, self.list.len());
        self.list.push(Word { text: text.into(), from: from.into(), times: 1, part });
    }

    pub fn text(&mut self, text: &str, name: &str) {
        for (i, line) in text.lines().enumerate() {
            let mut line = line.to_string();
            for r in &self.secrets {
                line = r.replace_all(&line, " ").into_owned();
            }
            let from = format!("{name}:{}", i + 1);
            let tokens: Vec<String> = self.token.find_iter(&line).map(|m| m.as_str().to_string()).collect();
            for t in tokens {
                let ending = t.rsplit_once('.').map(|(_, e)| e.to_lowercase());
                match ending {
                    Some(e) if KNOWN_ENDINGS.contains(&e.as_str()) => self.add(&t, &from),
                    _ => t.split('.').for_each(|p| self.add(p, &from)),
                }
            }
        }
    }

    /// A file or a whole folder. Program files are searched for readable text.
    pub fn path(&mut self, path: &Path) -> Result<usize, String> {
        let root = if path.is_dir() { path } else { path.parent().unwrap_or(path) };
        let mut todo = vec![path.to_path_buf()];
        let mut files = 0;
        while let Some(p) = todo.pop() {
            let meta = fs::symlink_metadata(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            let name = p.strip_prefix(root).unwrap_or(&p).display().to_string();
            if p != root {
                if let Some(n) = p.file_name() {
                    self.add(&n.to_string_lossy(), &format!("file name {name}"));
                }
            }
            if meta.is_dir() {
                let mut inside: Vec<_> = fs::read_dir(&p).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).collect();
                inside.sort();
                todo.extend(inside.into_iter().rev());
            } else if meta.is_file() && meta.len() <= MAX_FILE {
                if let Ok(data) = fs::read(&p) {
                    files += 1;
                    self.text(&readable(&data), &name);
                }
            }
        }
        Ok(files)
    }

    /// Reads the start page and up to `max` pages, scripts and styles below the same folder.
    pub fn pages(&mut self, http: &Client, folder: &str, max: usize) -> Result<usize, Stop> {
        let mut todo = VecDeque::from([folder.to_string()]);
        let mut seen: HashSet<String> = todo.iter().cloned().collect();
        let mut read = 0;
        while let Some(p) = todo.pop_front() {
            if read >= max {
                break;
            }
            let a = http.get_any(&Ask { method: "GET", path: p.clone(), vary: "", why: "learn words from a page", replay: false })?;
            if crate::http::is_down(a.status) {
                return Err(Stop::Down(a.status));
            }
            read += 1;
            if let (200, Some((f, n))) = (a.status, p.rsplit_once('/').filter(|(_, n)| !n.is_empty())) {
                self.real.push((format!("{f}/"), n.to_string()));
            }
            let mut targets = vec![a.location.split(['?', '#']).next().unwrap_or("").to_string()];
            let text = String::from_utf8_lossy(&a.body).into_owned();
            // A 404 page only tells about the server, not about this site.
            if a.status != 404 {
                self.text(&text, &p);
                targets.extend(self.link.captures_iter(&text).map(|c| c[1].to_string()));
            }
            for t in targets {
                if let Some(t) = resolve(http.origin(), &p, &t) {
                    if t.starts_with(folder) && is_safe(&t) && seen.insert(t.clone()) {
                        todo.push_back(t);
                    }
                }
            }
        }
        Ok(read)
    }
}

/// Pages whose name suggests an action are not opened.
fn is_safe(path: &str) -> bool {
    let p = path.to_lowercase();
    !["logout", "logoff", "signout", "delete", "remove", "reset", "clear", "unsubscribe"].iter().any(|w| p.contains(w))
}

fn resolve(origin: &str, page: &str, link: &str) -> Option<String> {
    let link = link.trim().replace("&amp;", "&");
    let path = if let Some(rest) = link.strip_prefix(origin) {
        rest.to_string()
    } else if link.is_empty() || link.contains(':') || link.starts_with("//") {
        return None;
    } else if link.starts_with('/') {
        link
    } else {
        format!("{}{link}", &page[..=page.rfind('/')?])
    };
    let mut parts: Vec<&str> = vec![];
    for s in path.split('/').skip(1) {
        match s {
            "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    let path = format!("/{}", parts.join("/"));
    path.bytes().all(|b| b.is_ascii_graphic() && !b"\"<>\\^`{}|".contains(&b)).then_some(path)
}

/// Text as it is; from program files only the readable strings (normal and UTF-16).
fn readable(data: &[u8]) -> String {
    if data.starts_with(&[0xff, 0xfe]) {
        let u: Vec<u16> = data[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return String::from_utf16_lossy(&u);
    }
    if !data.iter().take(4096).any(|&b| b == 0) {
        return String::from_utf8_lossy(data).into_owned();
    }
    let ok = |b: u8| (0x20..0x7f).contains(&b);
    let mut out = String::new();
    let mut keep = |s: &mut String| {
        if s.len() >= 5 {
            out.push_str(s);
            out.push('\n');
        }
        s.clear();
    };
    let mut run = String::new();
    for &b in data {
        if ok(b) {
            run.push(b as char)
        } else {
            keep(&mut run)
        }
    }
    keep(&mut run);
    let mut i = 0;
    while i + 1 < data.len() {
        if ok(data[i]) && data[i + 1] == 0 {
            run.push(data[i] as char);
            i += 2;
        } else {
            keep(&mut run);
            i += 1;
        }
    }
    keep(&mut run);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn has(w: &Words, s: &str) -> bool {
        w.all().iter().any(|x| x.text.eq_ignore_ascii_case(s))
    }

    #[test]
    fn learns_names_parts_and_places() {
        let mut w = Words::new();
        w.text("x\n<add key=\"DataFolder\" value=\"AlpineCustomerReports\" />", "Web.config");
        assert!(has(&w, "CustomerReports") && has(&w, "Alpine"));
        let d = w.all().iter().find(|x| x.text == "AlpineCustomerReports").unwrap();
        assert_eq!(d.from, "Web.config:2");
        w.add("krvoreports", "found");
        w.add_remainders(&["reports".into()]);
        assert!(has(&w, "krvo"));
    }

    #[test]
    fn never_learns_secrets() {
        let mut w = Words::new();
        w.text(r#"<add key="DbPassword" value="Hunter2Summer"/> <add connectionString="Server=APPSRV;User ID=appuser1;Password=Winter9Rain;"/>"#, "a");
        w.text(r#"password: "OtherValue" validationKey="ABCDEFKEY" $pwd = 'QuotedOne'; apiKey: PlainOne"#, "a");
        for s in ["Hunter2Summer", "appuser1", "Winter9Rain", "OtherValue", "ABCDEFKEY", "QuotedOne", "PlainOne"] {
            assert!(!has(&w, s), "{s} was learned");
        }
        assert!(has(&w, "APPSRV"));
    }

    #[test]
    fn links_stay_on_the_site() {
        let r = |l: &str| resolve("https://a.test", "/app/x/default.aspx", l);
        assert_eq!(r("../js/a.js").as_deref(), Some("/app/js/a.js"));
        assert_eq!(r("https://a.test/app/b").as_deref(), Some("/app/b"));
        assert_eq!(r("https://b.test/app/b"), None);
        assert_eq!(r("//b.test/x"), None);
        assert_eq!(r("javascript:x()"), None);
        assert!(!is_safe("/app/Logout.aspx"));
    }

    #[test]
    fn reads_strings_from_programs() {
        let mut d = vec![0u8, 1, 2];
        d.extend(b"RptViewer\0");
        d.extend("wait.aspx".encode_utf16().flat_map(u16::to_le_bytes));
        let s = readable(&d);
        assert!(s.contains("RptViewer") && s.contains("wait.aspx"));
    }
}
