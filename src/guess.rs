//! Builds full names that fit a short name, most likely first.
use crate::learn::{Word, Words};
use crate::model::{stem, Clue, Model, Site};
use crate::shortname::{digits, fits, may_be_hash, roll};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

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
    /// Useful names that have no ~1 short name.
    pub plain: Vec<String>,
    pub extensions: HashMap<String, Vec<String>>,
    english: String,
    model: OnceLock<Model>,
    /// The most likely word for some visible letters. It is asked for again and again.
    hints: Mutex<HashMap<String, Option<String>>>,
    /// Names of the word model that fit a hash. Site words are added elsewhere, so this never changes.
    hashed: Mutex<HashMap<String, Arc<Hashed>>>,
}

/// Name, score and the words it is made of.
type Hashed = Vec<(String, f32, String)>;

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
            names.extend(
                lines(&String::from_utf8_lossy(&s)).into_iter().map(|l| l.trim_matches('/').to_string()).filter(|l| !l.contains('/')),
            );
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
            plain: lines(&read("plain.txt", include_str!("../words/plain.txt"))?),
            extensions,
            english: read("english.txt", include_str!("../words/english.txt"))?,
            model: OnceLock::new(),
            hints: Mutex::default(),
            hashed: Mutex::default(),
        })
    }
}

impl Lists {
    /// Takes names out of the lists. The benchmark uses this to test with unknown names.
    pub fn forget(&mut self, gone: &HashSet<String>) {
        self.common.retain(|(_, n)| !gone.contains(n));
        self.names.retain(|n| !gone.contains(n));
        self.model = OnceLock::new();
        self.hints = Mutex::default();
        self.hashed = Mutex::default();
    }
    /// Counted from the lists at the first use, which takes less than a second.
    pub fn model(&self) -> &Model {
        self.model
            .get_or_init(|| Model::train(self.common_names().chain(self.names.iter().map(String::as_str)), &self.names, &self.english))
    }
    fn hashed(&self, base: &str, ext: &str, exts: &[String]) -> Arc<Hashed> {
        let mut all = self.hashed.lock().unwrap_or_else(|e| e.into_inner());
        let make = || {
            let mut out = Hashed::new();
            let (two, want) = base.split_at(base.len() - 4);
            for name in self
                .names
                .iter()
                .chain(self.common.iter().map(|(_, n)| n))
                .filter(|n| n.get(..two.len()).is_some_and(|s| s.eq_ignore_ascii_case(two)))
            {
                for n in [name.clone(), name.to_lowercase(), name.to_uppercase()].into_iter().filter(|n| fits(n, base, ext)) {
                    out.push((n, -5.0, format!("\"{name}\" (list of common names)")));
                }
            }
            let tails: Vec<String> = exts.iter().map(|e| if e.is_empty() { String::new() } else { format!(".{e}") }).collect();
            let good: Vec<Vec<bool>> = tails.iter().map(|t| states(want, std::slice::from_ref(t))).collect();
            for s in self.model().guess(two, HASHED, &Site::default()) {
                for n in spellings(&s.text, &s.parts) {
                    let state = roll(0, &n) as usize;
                    out.extend(
                        tails.iter().zip(&good).filter(|(_, g)| g[state]).map(|(t, _)| (format!("{n}{t}"), s.score, s.parts.clone())),
                    );
                }
            }
            Arc::new(out)
        };
        all.entry(format!("{base}.{ext}")).or_insert_with(make).clone()
    }
    fn hint(&self, base: &str) -> Option<String> {
        let mut hints = self.hints.lock().unwrap_or_else(|e| e.into_inner());
        hints
            .entry(base.to_string())
            .or_insert_with(|| self.model().guess(base, 1, &Site::default()).first().map(|s| s.text.clone()))
            .clone()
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
    /// A word of this site is part of it.
    #[serde(skip)]
    from_site: bool,
    #[serde(skip)]
    weak: bool,
    /// It stands in the list exactly like this.
    #[serde(skip)]
    listed: bool,
}

/// The first names of the list are more likely than the last ones, but not much more. A larger number makes it flatter.
const FLAT: f32 = 3000.0;
/// Advantage of a name from the list over an equally likely one of the word model.
const LISTED: f32 = 2.0;
/// How much the word model decides about the order of listed names. The rest is their place in the list.
const NATURAL: f32 = 0.5;
/// Share of the guesses where all sources take turns.
const MIXED: f32 = 0.6;
/// Share of names with an addition such as _old, and how many names are tried with one.
const WITH_ENDING: f32 = 0.08;
const ENDED: usize = 80;
/// Names of the word model that are compared with a hash.
const HASHED: usize = 40_000;
/// How much a confirmed name, a word from a page or file, and a guess from visible letters count for the site.
const FOUND: f32 = 4.0;
const SEEN: f32 = 0.5;
const HINT: f32 = 1.0;
const SEPARATORS: [(&str, f32); 5] = [("", 0.0), ("_", 6.0), ("-", 8.0), (" ", 14.0), (".", 16.0)];

/// Upper case without the characters Windows drops, to compare with the visible letters.
fn squeeze(s: &str) -> String {
    s.chars().filter(|c| *c != ' ' && *c != '.').flat_map(char::to_uppercase).collect()
}

struct Part<'a> {
    text: &'a str,
    sq: String,
    score: f32,
    why: String,
    learned: bool,
}

struct Maker<'a> {
    base: &'a str,
    ext: &'a str,
    hash: bool,
    exts: Vec<String>,
    step: f32,
    from_site: bool,
    weak: bool,
    listed: bool,
    best: HashMap<String, Guess>,
}

impl Maker<'_> {
    /// `stem` gets every possible ending, then the exact Windows rule decides.
    fn stem(&mut self, stem: &str, score: f32, level: &'static str, why: &dyn Fn() -> String) {
        for i in 0..self.exts.len() {
            let e = &self.exts[i];
            let name = if e.is_empty() { stem.to_string() } else { format!("{stem}.{e}") };
            self.name(name, score - i as f32 * self.step * if score < 0.0 { 2.0 } else { 8.0 }, level, why);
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
            self.best
                .insert(key, Guess { name, level, why: why(), score, from_site: self.from_site, weak: self.weak, listed: self.listed });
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

/// Every state of the checksum that ends in the wanted digits after one of the `tails`.
fn states(want: &str, tails: &[String]) -> Vec<bool> {
    let good: Vec<bool> = (0..=u16::MAX).map(|c| digits(c) == want).collect();
    (0..=u16::MAX).map(|c| tails.iter().any(|t| good[roll(c, t) as usize])).collect()
}

/// A hash is checked on this computer, so very many combinations cost no request at all.
fn hash_joins(m: &mut Maker, parts: &[Part]) {
    let two: String = m.base.chars().take(m.base.chars().count() - 4).collect();
    let want = m.base[two.len()..].to_string();
    let title = |s: &str| s.get(..1).map_or(String::new(), |a| a.to_uppercase()) + s.get(1..).unwrap_or("");
    let spelled = |s: &str| [s.to_string(), title(s), s.to_lowercase(), s.to_uppercase()];
    let numbers: Vec<String> = std::iter::once(String::new()).chain((1..=12).map(|i| i.to_string())).collect();
    let seconds: Vec<(&Part, [String; 4])> = parts.iter().take(1500).map(|p| (p, spelled(p.text))).collect();
    for (sep, minus) in SEPARATORS.iter().take(4) {
        // What can follow after two words: Report5.txt, Report_5.txt, Report 5.txt
        let tails: Vec<(String, bool)> = numbers
            .iter()
            .flat_map(|n| {
                let n_text = if n.is_empty() { String::new() } else { format!("{sep}{n}") };
                m.exts.iter().map(move |e| (if e.is_empty() { n_text.clone() } else { format!("{n_text}.{e}") }, !n.is_empty()))
            })
            .collect();
        let lower = states(&want, &tails.iter().map(|t| t.0.clone()).collect::<Vec<_>>());
        let upper = states(&want, &tails.iter().map(|t| t.0.to_uppercase()).collect::<Vec<_>>());
        for a in parts.iter().filter(|p| p.sq.starts_with(&two)) {
            for (form, first) in spelled(a.text).iter().enumerate() {
                let state = roll(roll(0, first), sep);
                for (b, second) in &seconds {
                    let table = if form == 3 { &upper } else { &lower };
                    if !table[roll(state, &second[form]) as usize] {
                        continue;
                    }
                    for (tail, numbered) in &tails {
                        let tail = if form == 3 { tail.to_uppercase() } else { tail.clone() };
                        let extra = if *numbered { 3.0 } else { 0.0 };
                        let name = format!("{first}{sep}{}{tail}", second[form]);
                        m.name(name, a.score + b.score - minus - extra, "joined words", &|| format!("{} + {}, hash fits", a.why, b.why));
                    }
                }
            }
        }
    }
}

/// What is known about the site when a name is guessed.
pub struct Known<'a> {
    pub words: &'a Words,
    pub site: Site,
    /// File endings seen on the site. With .aspx pages there are rarely .asp pages.
    endings: HashSet<String>,
}

impl<'a> Known<'a> {
    /// `bases` are the visible letters of all short names. PATIEN tells that "patient" is a word of this site.
    pub fn new(words: &'a Words, lists: &Lists, bases: &[&str]) -> Known<'a> {
        let model = lists.model();
        let hints: Vec<String> = bases.iter().filter(|b| b.len() == 6 && !may_be_hash(b)).filter_map(|b| lists.hint(b)).collect();
        let listed: HashSet<String> = lists.names.iter().map(|n| n.to_lowercase()).collect();
        // web.config and the like are the same everywhere, so they tell nothing about this site.
        let own = words.all().iter().filter(|w| !w.part && !listed.contains(&w.text.to_lowercase()));
        let clue = |w: &'a Word| {
            let real = w.from.starts_with("found");
            Clue { name: if real { stem(&w.text) } else { &w.text }, weight: if real { FOUND } else { SEEN }, real }
        };
        let site = model.site(own.map(clue).chain(hints.iter().map(|h| Clue { name: h, weight: HINT, real: false })));
        let endings = words
            .all()
            .iter()
            .filter(|w| w.from.starts_with("found") || w.from.contains(':'))
            .filter_map(|w| w.text.rsplit_once('.'))
            .map(|(_, e)| e.to_lowercase())
            .collect();
        Known { words, site, endings }
    }
}

pub fn make(base: &str, ext: &str, known: &Known, lists: &Lists, max: usize) -> Vec<Guess> {
    let words = known.words;
    let hash = may_be_hash(base);
    let exts =
        if ext.is_empty() { vec![String::new()] } else { lists.extensions.get(ext).cloned().unwrap_or_else(|| vec![ext.to_lowercase()]) };
    let listed: HashSet<&str> = lists.names.iter().map(String::as_str).collect();
    // An ending that the site uses comes first, and the others are less likely then.
    let mut exts = exts;
    let used = exts.iter().any(|e| known.endings.contains(e));
    exts.sort_by_key(|e| !known.endings.contains(e));
    let step = if used { 2.5 } else { 1.0 };
    let mut m = Maker { base, ext, hash, exts, step, from_site: true, weak: false, listed: false, best: HashMap::new() };

    let mut parts: Vec<Part> = words
        .all()
        .iter()
        .map(|w: &Word| Part {
            text: &w.text,
            sq: squeeze(&w.text),
            learned: true,
            score: if w.part { 24.0 } else { 30.0 } + (w.times.min(50) as f32).ln(),
            why: format!("\"{}\" ({})", w.text, w.from),
        })
        .collect();
    let total = lists.names.len().max(1) as f32;
    parts.extend(lists.names.iter().enumerate().map(|(i, n)| Part {
        text: n,
        sq: squeeze(n),
        learned: false,
        score: 20.0 - 6.0 * i as f32 / total,
        why: format!("\"{n}\" (word list)"),
    }));

    let joins = if ext.is_empty() { &lists.joins_folders } else { &lists.joins_pages };
    let count = joins.len().max(1) as f32;
    parts.extend(joins.iter().enumerate().filter(|(_, n)| !listed.contains(n.as_str())).map(|(i, n)| Part {
        text: n,
        sq: squeeze(n),
        learned: false,
        score: 19.0 - 9.0 * i as f32 / count,
        why: format!("\"{n}\" (word list)"),
    }));

    // Levels 1 and 2: one word is already the whole name.
    for p in parts.iter().filter(|p| hash || p.learned) {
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

    // Names from the lists get a probability, so that they can be sorted together with those of the word model.
    let mut likely =
        Maker { base, ext, hash, exts: m.exts.clone(), step, from_site: false, weak: false, listed: false, best: HashMap::new() };
    let count = (lists.names.len() + lists.common.len()) as f32;
    let share = |i: usize| -((i as f32 + FLAT) * (count / FLAT + 1.0).ln()).ln();
    // With a hash the lists were already searched, see `hashed`.
    for (i, name) in lists.names.iter().enumerate().filter(|_| !hash) {
        if likely.starts(&squeeze(name)) {
            likely.stem(name, LISTED + share(i), "known word", &|| format!("\"{name}\" (word list)"));
        }
    }
    for (i, (sq, name)) in lists.common.iter().enumerate().filter(|_| !hash) {
        if likely.starts(sq) {
            let score = LISTED + NATURAL * lists.model().score(stem(name), &known.site) + (1.0 - NATURAL) * share(i);
            likely.listed = true;
            likely.name(name.clone(), score, "known word", &|| format!("\"{name}\" (list of common names)"));
            likely.listed = false;
            if !ext.is_empty() {
                let stem = name.rsplit_once('.').map_or(name.as_str(), |(a, _)| a);
                likely.stem(stem, score - 1.5, "known word", &|| format!("\"{stem}\" (list of common names)"));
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
    let mut firsts: Vec<(String, f32, String, bool, bool)> = parts
        .iter()
        .filter(|p| p.sq.len() >= 2 && (base.starts_with(&p.sq) || p.sq.starts_with(base)))
        .map(|p| (if p.learned { stem(p.text) } else { p.text }.to_string(), p.score, p.why.clone(), p.learned, p.learned))
        .collect();
    for p in &lists.prefixes {
        if base.starts_with(&squeeze(p)) {
            firsts.push((p.clone(), 27.0, format!("\"{p}\" (prefix list)"), true, false));
        }
    }
    for n in 1..=5 {
        if !hash && base.len() == 6 {
            let p = base[..n].to_lowercase();
            if p.chars().all(|c| c.is_ascii_alphanumeric()) {
                firsts.push((p.clone(), 16.0 - n as f32, format!("\"{p}\" (letters read from the server)"), true, false));
            }
        }
    }
    // A hash was already compared with all pairs of words.
    for (first, s1, why1, usable, learned) in firsts.iter().filter(|_| !hash) {
        for (sep, minus) in SEPARATORS {
            let head = squeeze(&format!("{first}{sep}"));
            if !(head.starts_with(base) || base.starts_with(&head)) {
                continue;
            }
            let rest = base.get(head.len()..).unwrap_or("");
            for p in &parts {
                // Two words from the lists are the work of the word model.
                if !usable && !p.learned {
                    continue;
                }
                let continues = p.sq.starts_with(rest) || (base.len() < 6 && rest.starts_with(&p.sq));
                if p.sq.len() < 2 || !continues || p.text.eq_ignore_ascii_case(first) {
                    continue;
                }
                m.from_site = *learned || p.learned;
                // Joining is only convincing when the second word explains some of the visible letters.
                m.weak = rest.len() < 3 && (!*learned || p.learned);
                // More visible letters explained by the second word = more certain.
                let score = s1 + p.score + 3.0 * rest.len() as f32 - minus;
                let joined = format!("{first}{sep}{}", if p.learned { stem(p.text) } else { p.text });
                m.stem(&joined.to_lowercase(), score, "joined words", &|| format!("{why1} + {}", p.why));
            }
        }
    }

    // Level 4: usual additions such as _old, bak or 2010.
    for p in &parts {
        if p.sq.len() < 3 || !(p.sq.starts_with(base) || base.starts_with(&p.sq)) {
            continue;
        }
        m.from_site = p.learned;
        m.weak = false;
        for (i, e) in lists.endings.iter().enumerate() {
            let name = format!("{}{e}", p.text);
            m.stem(&name, 30.0 + p.score - i as f32 * 0.12, "variation", &|| format!("{} + \"{e}\" (ending list)", p.why));
        }
    }

    if hash {
        for (name, score, parts) in lists.hashed(base, ext, &m.exts).iter() {
            likely.name(name.clone(), *score, "known word", &|| format!("{parts}, hash fits"));
        }
        m.best.extend(likely.best.into_iter().map(|(k, g)| (k, Guess { score: g.score + 90.0, ..g })));
        return sorted(m).into_iter().take(max).collect();
    }
    if base.len() > 2 {
        for s in lists.model().guess(base, max, &known.site) {
            likely.stem(&s.text, s.score, "word model", &|| s.parts.clone());
        }
        // Old copies and versions of every likely name.
        let best: Vec<(String, f32, String)> =
            sorted_ref(&likely).iter().take(ENDED).map(|g| (g.name.clone(), g.score, g.why.clone())).collect();
        for (name, score, why) in best {
            let stem = name.rfind('.').filter(|i| *i > 0).map_or(name.as_str(), |i| &name[..i]);
            for (i, e) in lists.endings.iter().enumerate() {
                let share = (WITH_ENDING / ((i + 3) as f32 * (lists.endings.len() as f32 / 3.0 + 1.0).ln())).ln();
                likely.stem(&format!("{stem}{e}"), score + share, "variation", &|| format!("{why} + \"{e}\" (ending list)"));
            }
        }
    }
    let (site, usual): (Vec<Guess>, Vec<Guess>) = sorted(m).into_iter().partition(|g| g.from_site && !g.weak);
    // What the site itself taught comes first, then all three in turn.
    let sure = site.iter().take_while(|g| g.score >= 90.0).count();
    let place = |i: usize| if i < sure { i as f32 * 0.1 } else { sure as f32 * 0.1 + (i - sure) as f32 * 2.0 };
    let mut out: Vec<(f32, Guess)> = site.into_iter().enumerate().map(|(i, g)| (place(i), g)).collect();
    out.extend(sorted(likely).into_iter().enumerate().map(|(i, g)| (sure as f32 * 0.1 + 0.5 + i as f32 * 1.2, g)));
    out.extend(usual.into_iter().enumerate().map(|(i, g)| (3.0 + i as f32 * 6.0, g)));
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut seen = HashSet::new();
    let out: Vec<Guess> = out.into_iter().map(|(_, g)| g).filter(|g| seen.insert(g.name.to_lowercase())).collect();
    // The last part of the guesses is for names that really exist somewhere, even if they look unusual.
    let mixed = (max as f32 * MIXED) as usize;
    let mut first = out;
    let mut rest = first.split_off(mixed.min(first.len()));
    rest.sort_by_key(|g| !g.listed);
    first.extend(rest);
    first.truncate(max);
    first
}

/// customer report, Customer report, Customer Report. A hash depends on it.
fn spellings(text: &str, parts: &str) -> [String; 3] {
    let mut all = String::new();
    let mut rest = text;
    for p in parts.split(" + ") {
        let at = rest.find(p).unwrap_or(0);
        all.push_str(&rest[..at]);
        all.extend(p.chars().take(1).map(|c| c.to_ascii_uppercase()));
        all.extend(p.chars().skip(1));
        rest = rest.get(at + p.len()..).unwrap_or("");
    }
    all.push_str(rest);
    let first = text.chars().take(1).map(|c| c.to_ascii_uppercase()).chain(text.chars().skip(1)).collect();
    [text.to_string(), first, all]
}

fn sorted_ref<'a>(m: &'a Maker) -> Vec<&'a Guess> {
    let mut out: Vec<&Guess> = m.best.values().collect();
    out.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.name.cmp(&b.name)));
    out
}

fn sorted(m: Maker) -> Vec<Guess> {
    let mut out: Vec<Guess> = m.best.into_values().collect();
    out.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.name.cmp(&b.name)));
    out
}

/// Names from an AI program, with or without an ending. Only those that fit are kept.
pub fn from_names(names: &[String], base: &str, ext: &str, lists: &Lists) -> Vec<Guess> {
    let mut exts = vec![String::new()];
    if !ext.is_empty() {
        exts.extend(lists.extensions.get(ext).cloned().unwrap_or_else(|| vec![ext.to_lowercase()]).into_iter().map(|e| format!(".{e}")));
    }
    let all = names.iter().flat_map(|n| exts.iter().map(move |e| format!("{n}{e}")));
    all.filter(|n| fits(n, base, ext))
        .map(|name| Guess {
            name,
            level: "AI",
            why: "suggested by the AI program".into(),
            score: 0.0,
            from_site: true,
            weak: false,
            listed: false,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shortname::checksum;

    fn rank(base: &str, ext: &str, w: &mut Words, want: &str) -> usize {
        let l = Lists::load(None, &[]).unwrap();
        w.add_remainders(&l.names);
        let g = make(base, ext, &Known::new(w, &l, &[]), &l, 300);
        let r = g
            .iter()
            .position(|g| g.name.eq_ignore_ascii_case(want))
            .unwrap_or_else(|| panic!("{want} not guessed; first: {:?}", g.iter().take(10).map(|g| &g.name).collect::<Vec<_>>()));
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
    fn hash_names_from_the_word_model() {
        assert_eq!(spellings("sales_report2", "sales + report + 2"), ["sales_report2", "Sales_report2", "Sales_Report2"]);
        let name = "Invoice Details.csv";
        let base = format!("IN{}", checksum(name));
        assert!(rank(&base, "CSV", &mut Words::new(), name) <= 30);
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
        for g in make("HORIZO", "", &Known::new(&w, &l, &["HORIZO"]), &l, 300) {
            assert!(fits(&g.name, "HORIZO", ""), "{}", g.name);
        }
    }
}
