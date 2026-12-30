//! Builds full names that fit a short name, most likely first.
use crate::learn::{Word, Words};
use crate::shortname::{checksum, fits, may_be_hash};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// The editable lists in `words/`. The built-in copies are used when a file is missing.
pub struct Lists {
    pub names: Vec<String>,
    /// Many names from real sites, with their squeezed form. Good as a whole name, too many to join.
    common: Vec<(String, String)>,
    /// Words that often end longer names.
    joins_pages: Vec<String>,
    joins_folders: Vec<String>,
    pub prefixes: Vec<String>,
    pub endings: Vec<String>,
    pub extensions: HashMap<String, Vec<String>>,
}

fn lines(s: &str) -> Vec<String> {
    s.lines().map(|l| l.split('#').next().unwrap_or("").trim().to_string()).filter(|l| !l.is_empty()).collect()
}

impl Lists {
    pub fn load(dir: Option<&Path>, extra: &[std::path::PathBuf]) -> Result<Lists, String> {
        let read = |file: &str, built_in: &str| match dir.map(|d| d.join(file)).filter(|p| p.exists()) {
            Some(p) => std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display())),
            None => Ok(built_in.to_string()),
        };
        let mut names = lines(&read("names.txt", include_str!("../words/names.txt"))?);
        for p in extra {
            let s = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
            names.extend(lines(&String::from_utf8_lossy(&s)).into_iter().map(|l| l.trim_matches('/').to_string()).filter(|l| !l.contains('/')));
        }
        let common = lines(&read("common.txt", include_str!("../words/common.txt"))?);
        let mut extensions = HashMap::new();
        for l in lines(&read("extensions.txt", include_str!("../words/extensions.txt"))?) {
            let mut w = l.split_whitespace().map(str::to_string);
            if let Some(k) = w.next() {
                extensions.insert(k.to_uppercase(), w.collect());
            }
        }
        Ok(Lists {
            names,
            common: common.into_iter().map(|n| (squeeze(&n), n)).collect(),
            joins_pages: lines(&read("joins_pages.txt", include_str!("../words/joins_pages.txt"))?),
            joins_folders: lines(&read("joins_folders.txt", include_str!("../words/joins_folders.txt"))?),
            prefixes: lines(&read("prefixes.txt", include_str!("../words/prefixes.txt"))?),
            endings: lines(&read("endings.txt", include_str!("../words/endings.txt"))?),
            extensions,
        })
    }
}

impl Lists {
    /// Takes names out of the lists. The benchmark uses this to test with unknown names.
    pub fn forget(&mut self, gone: &HashSet<String>) {
        self.common.retain(|(_, n)| !gone.contains(n));
        self.names.retain(|n| !gone.contains(n));
    }
    pub fn common_names(&self) -> impl Iterator<Item = &str> {
        self.common.iter().map(|(_, n)| n.as_str())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Guess {
    pub name: String,
    pub level: &'static str,
    pub why: String,
    #[serde(skip)]
    score: f32,
}

const SEPARATORS: [(&str, f32); 5] = [("", 0.0), ("_", 6.0), ("-", 8.0), (" ", 14.0), (".", 16.0)];

/// Upper case without the characters Windows drops, to compare with the visible letters.
fn squeeze(s: &str) -> String {
    s.chars().filter(|c| *c != ' ' && *c != '.').flat_map(char::to_uppercase).collect()
}

struct Part<'a> { text: &'a str, sq: String, score: f32, why: String, learned: bool }

struct Maker<'a> {
    base: &'a str,
    ext: &'a str,
    hash: bool,
    exts: Vec<String>,
    best: HashMap<String, Guess>,
}

impl Maker<'_> {
    /// `stem` gets every possible ending, then the exact Windows rule decides.
    fn stem(&mut self, stem: &str, score: f32, level: &'static str, why: &dyn Fn() -> String) {
        for i in 0..self.exts.len() {
            let e = &self.exts[i];
            let name = if e.is_empty() { stem.to_string() } else { format!("{stem}.{e}") };
            self.name(name, score - i as f32 * 8.0, level, why);
        }
    }

    fn name(&mut self, name: String, score: f32, level: &'static str, why: &dyn Fn() -> String) {
        let mut forms = vec![name.clone()];
        if self.hash {
            // The hash depends on the case, so other spellings may be the right one.
            forms.extend([name.to_lowercase(), name.to_uppercase()]);
        }
        let Some(name) = forms.into_iter().find(|n| fits(n, self.base, self.ext)) else { return };
        let key = name.to_lowercase();
        if self.best.get(&key).is_none_or(|g| g.score < score) {
            self.best.insert(key, Guess { name, level, why: why(), score });
        }
    }

    fn starts(&self, squeezed: &str) -> bool {
        self.hash || squeezed.starts_with(self.base) || (self.base.len() < 6 && self.base.starts_with(squeezed))
    }
}

/// The same name with other numbers. The last number in the name counts.
fn series(name: &str) -> Vec<String> {
    let Some(end) = name.rfind(|c: char| c.is_ascii_digit()).map(|i| i + 1) else { return vec![] };
    let start = name[..end].rfind(|c: char| !c.is_ascii_digit()).map_or(0, |i| i + 1);
    let Ok(n) = name[start..end].parse::<u32>() else { return vec![] };
    let range = match end - start {
        4 if (1990..=2040).contains(&n) => n - 10..=n + 10,
        1..=3 => 0..=n.max(10) + 10,
        _ => return vec![],
    };
    let width = end - start;
    range.filter(|i| *i != n).map(|i| format!("{}{i:0width$}{}", &name[..start], &name[end..])).collect()
}

/// A hash is checked on this computer, so very many combinations cost no request at all.
fn hash_joins(m: &mut Maker, parts: &[Part]) {
    let two: String = m.base.chars().take(m.base.chars().count() - 4).collect();
    let want = &m.base[two.len()..].to_string();
    let title = |s: &str| s.get(..1).map_or(String::new(), |a| a.to_uppercase()) + s.get(1..).unwrap_or("");
    let numbers: Vec<String> = std::iter::once(String::new()).chain((1..=12).map(|i| i.to_string())).collect();
    for a in parts.iter().filter(|p| p.sq.starts_with(&two)) {
        for b in parts.iter().take(1500) {
            for (sep, minus) in SEPARATORS.iter().take(4) {
                let (first, second) = (a.text, b.text);
                for joined in [format!("{first}{sep}{second}"), format!("{}{sep}{}", title(first), title(second))] {
                    for n in &numbers {
                        // Report5, Report_5, Report 5
                        let name = if n.is_empty() { joined.clone() } else { format!("{joined}{sep}{n}") };
                        for i in 0..m.exts.len() {
                            let full = if m.exts[i].is_empty() { name.clone() } else { format!("{name}.{}", m.exts[i]) };
                            // Quick look first, the exact rule follows in m.name.
                            if ![checksum(&full), checksum(&full.to_lowercase()), checksum(&full.to_uppercase())].iter().any(|c| c == want) {
                                continue;
                            }
                            let extra = if n.is_empty() { 0.0 } else { 3.0 };
                            m.name(full, a.score + b.score - minus - extra, "joined words", &|| format!("{} + {}, hash fits", a.why, b.why));
                        }
                    }
                }
            }
        }
    }
}

pub fn make(base: &str, ext: &str, words: &Words, lists: &Lists, max: usize) -> Vec<Guess> {
    let hash = may_be_hash(base);
    let exts = if ext.is_empty() { vec![String::new()] } else {
        lists.extensions.get(ext).cloned().unwrap_or_else(|| vec![ext.to_lowercase()])
    };
    let known: HashSet<&str> = lists.names.iter().map(String::as_str).collect();
    let mut m = Maker { base, ext, hash, exts, best: HashMap::new() };

    let mut parts: Vec<Part> = words.all().iter().map(|w: &Word| Part {
        text: &w.text, sq: squeeze(&w.text), learned: true,
        score: if w.part { 24.0 } else { 30.0 } + (w.times.min(50) as f32).ln(),
        why: format!("\"{}\" ({})", w.text, w.from),
    }).collect();
    let total = lists.names.len().max(1) as f32;
    parts.extend(lists.names.iter().enumerate().map(|(i, n)| Part {
        text: n, sq: squeeze(n), learned: false, score: 20.0 - 6.0 * i as f32 / total, why: format!("\"{n}\" (word list)"),
    }));

    let joins = if ext.is_empty() { &lists.joins_folders } else { &lists.joins_pages };
    let count = joins.len().max(1) as f32;
    parts.extend(joins.iter().enumerate().filter(|(_, n)| !known.contains(n.as_str())).map(|(i, n)| Part {
        text: n, sq: squeeze(n), learned: false, score: 19.0 - 9.0 * i as f32 / count, why: format!("\"{n}\" (word list)"),
    }));

    // Levels 1 and 2: one word is already the whole name.
    for p in &parts {
        let level = if p.learned { "target word" } else { "known word" };
        if m.starts(&p.sq) {
            if p.learned && p.text.contains('.') {
                m.name(p.text.to_string(), 100.0 + p.score, level, &|| p.why.clone());
            }
            m.stem(p.text, 60.0 + p.score, level, &|| p.why.clone());
        } else if p.text.contains('.') {
            m.name(p.text.to_string(), 60.0 + p.score, level, &|| p.why.clone());
        }
    }

    let all = lists.common.len().max(1) as f32;
    for (i, (sq, name)) in lists.common.iter().enumerate() {
        if m.starts(sq) {
            let score = 80.0 - 12.0 * i as f32 / all;
            m.name(name.clone(), score, "known word", &|| format!("\"{name}\" (list of common names)"));
            if !ext.is_empty() {
                let stem = name.rsplit_once('.').map_or(name.as_str(), |(a, _)| a);
                m.stem(stem, score - 12.0, "known word", &|| format!("\"{stem}\" (list of common names)"));
            }
        }
    }

    // Numbered names: Report 5.txt also suggests Report 1.txt to Report 20.txt, and 2019 other years.
    for w in words.all().iter().filter(|w| !w.part) {
        for name in series(&w.text) {
            m.name(name, 95.0, "variation", &|| format!("same as \"{}\" with another number ({})", w.text, w.from));
        }
    }
    if hash {
        hash_joins(&mut m, &parts);
    }

    // Level 3: two parts. The first is a whole word, or unknown letters such as KRVO in KRVORE before a known word.
    let mut firsts: Vec<(String, f32, String)> = parts.iter()
        .filter(|p| p.sq.len() >= 2 && (base.starts_with(&p.sq) || p.sq.starts_with(base)))
        .map(|p| (p.text.to_string(), p.score, p.why.clone())).collect();
    for p in &lists.prefixes {
        if base.starts_with(&squeeze(p)) {
            firsts.push((p.clone(), 27.0, format!("\"{p}\" (prefix list)")));
        }
    }
    for n in 1..=5 {
        if !hash && base.len() == 6 {
            let p = base[..n].to_lowercase();
            if p.chars().all(|c| c.is_ascii_alphanumeric()) {
                firsts.push((p.clone(), 16.0 - n as f32, format!("\"{p}\" (letters read from the server)")));
            }
        }
    }
    for (first, s1, why1) in &firsts {
        for (sep, minus) in SEPARATORS {
            let head = squeeze(&format!("{first}{sep}"));
            if !(head.starts_with(base) || base.starts_with(&head)) {
                continue;
            }
            let rest = base.get(head.len()..).unwrap_or("");
            for p in &parts {
                let continues = p.sq.starts_with(rest) || (base.len() < 6 && rest.starts_with(&p.sq));
                if p.sq.len() < 2 || !continues || p.text.eq_ignore_ascii_case(first) {
                    continue;
                }
                // More visible letters explained by the second word = more certain.
                let score = s1 + p.score + 3.0 * rest.len() as f32 - minus;
                let joined = format!("{first}{sep}{}", p.text);
                // IIS ignores the case, only the hash form needs the original spelling.
                m.stem(&if hash { joined } else { joined.to_lowercase() }, score, "joined words", &|| format!("{why1} + {}", p.why));
            }
        }
    }

    // Level 4: usual additions such as _old, bak or 2010.
    for p in &parts {
        if p.sq.len() < 3 || !(p.sq.starts_with(base) || base.starts_with(&p.sq)) {
            continue;
        }
        for (i, e) in lists.endings.iter().enumerate() {
            let name = format!("{}{e}", p.text);
            m.stem(&name, 30.0 + p.score - i as f32 * 0.12, "variation", &|| format!("{} + \"{e}\" (ending list)", p.why));
        }
    }

    let mut out: Vec<Guess> = m.best.into_values().collect();
    out.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.name.cmp(&b.name)));
    out.truncate(max);
    out
}

/// Names from an AI program, with or without an ending. Only those that fit are kept.
pub fn from_names(names: &[String], base: &str, ext: &str, lists: &Lists) -> Vec<Guess> {
    let mut exts = vec![String::new()];
    if !ext.is_empty() {
        exts.extend(lists.extensions.get(ext).cloned().unwrap_or_else(|| vec![ext.to_lowercase()]).into_iter().map(|e| format!(".{e}")));
    }
    let all = names.iter().flat_map(|n| exts.iter().map(move |e| format!("{n}{e}")));
    all.filter(|n| fits(n, base, ext)).map(|name| Guess { name, level: "AI", why: "suggested by the AI program".into(), score: 0.0 }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rank(base: &str, ext: &str, w: &mut Words, want: &str) -> usize {
        let l = Lists::load(None, &[]).unwrap();
        w.add_remainders(&l.names);
        let g = make(base, ext, w, &l, 300);
        let r = g.iter().position(|g| g.name.eq_ignore_ascii_case(want)).unwrap_or_else(|| {
            panic!("{want} not guessed; first: {:?}", g.iter().take(10).map(|g| &g.name).collect::<Vec<_>>())
        });
        println!("{base} -> {want}: guess {} of {} ({})", r + 1, g.len(), g[r].why);
        r + 1
    }

    #[test]
    fn prefix_plus_a_word_from_a_config_file() {
        let mut w = Words::new();
        w.text("<add key=\"DataFolder\" value=\"AlpineCustomerReports\" />", "Web.config");
        assert!(rank("WSALPI", "", &mut w, "wsalpinecustomerreports") <= 20);
    }

    #[test]
    fn two_found_folders_give_the_archive() {
        let mut w = Words::new();
        w.add("krvoreports", "found folder");
        w.add("customerreports", "found folder");
        assert!(rank("KRVOCU", "ZIP", &mut w, "krvocustomerreports.zip") <= 20);
    }

    #[test]
    fn word_list_only() {
        let mut w = Words::new();
        assert!(rank("CUSTOM", "", &mut w, "customerreports") <= 100);
        assert!(rank("REPORT", "", &mut w, "reports_old") <= 200);
        assert!(rank("WEBCON", "BAK", &mut w, "web.config.bak") <= 30);
        assert!(rank("GLOBAL", "ASA", &mut w, "global.asax") <= 10);
    }

    #[test]
    fn numbered_names() {
        let mut w = Words::new();
        w.add("Customer Report 5.txt", "test");
        assert!(rank("CUSTOM", "TXT", &mut w, "Customer Report 2.txt") <= 30);
        assert!(series("log_2019").contains(&"log_2021".to_string()) && series("img007.png").contains(&"img012.png".to_string()));
        assert!(series("abc").is_empty() && series("a123456").is_empty());
    }

    #[test]
    fn hash_names_from_words_alone() {
        assert!(rank("CUB87E", "TXT", &mut Words::new(), "Customer Report 5.txt") <= 60);
    }

    #[test]
    fn hash_names() {
        let mut w = Words::new();
        w.add("Customer Report 5.txt", "test");
        assert_eq!(rank("CUB87E", "TXT", &mut w, "Customer Report 5.txt"), 1);
    }

    #[test]
    fn every_guess_fits() {
        let mut w = Words::new();
        w.text("Alpine horizon reports customer_portal", "x");
        let l = Lists::load(None, &[]).unwrap();
        for g in make("HORIZO", "", &w, &l, 300) {
            assert!(fits(&g.name, "HORIZO", ""), "{}", g.name);
        }
    }
}
