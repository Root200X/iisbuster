//! Runs the steps for a folder and then for the folders found in it.
use crate::confirm::{Checker, Proof};
use crate::enumerate::{self, Event, Short};
use crate::guess::{self, Guess, Lists};
use crate::http::{Client, Stop};
use crate::learn::Words;
use crate::oracle::{Oracle, Rng};
use serde::Serialize;
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;

/// IIS answers 404 for these even when they exist, so more than a few guesses are wasted.
const HIDDEN: [&str; 24] = ["ASA", "ASC", "MAS", "SKI", "BRO", "SIT", "CON", "CS", "CSP", "VB", "VBP", "LIC", "RES", "MDB", "LDB", "MDF",
    "LDF", "EXC", "BAK", "OLD", "ORI", "SQL", "INC", "INI"];
const HIDDEN_GUESSES: usize = 20;
/// Extra guesses in every later round, when newly found names give new ideas.
const EXTRA: usize = 30;

pub struct Settings {
    pub folder: String,
    pub start: String,
    pub number: u32,
    pub methods: Vec<String>,
    pub special: bool,
    pub depth: u32,
    pub guesses: usize,
    pub confirm: bool,
    pub check_only: bool,
    pub pages: usize,
    pub learn: Vec<PathBuf>,
    pub skip: Vec<String>,
    pub ai: Option<String>,
    pub ai_yes: bool,
}

#[derive(Debug, Serialize)]
pub struct FullName {
    pub name: String,
    pub level: &'static str,
    pub why: String,
    pub guess_number: usize,
    pub proof: Proof,
}

/// One set of visible letters. Several numbers (~1, ~2) can stand for several full names.
#[derive(Debug, Serialize)]
pub struct Group {
    pub shorts: Vec<Short>,
    pub full: Vec<FullName>,
    pub tried: usize,
    /// Guesses the server gives no answer about: hidden file types, a login page for everything, or --no-confirm.
    pub possible: Vec<Guess>,
    #[serde(skip)]
    seen: HashSet<String>,
}

impl Group {
    pub fn text(&self) -> String {
        self.shorts.iter().map(Short::text).collect::<Vec<_>>().join(", ")
    }
    fn likely(&self) -> String {
        self.possible.iter().take(3).map(|x| x.name.as_str()).collect::<Vec<_>>().join(", ")
    }
    pub fn hidden(&self) -> bool { HIDDEN.contains(&self.ext()) }
    pub fn open(&self) -> bool { self.full.len() < self.shorts.len() }
    fn base(&self) -> &str { &self.shorts[0].base }
    fn ext(&self) -> &str { &self.shorts[0].ext }
}

#[derive(Debug, Serialize)]
pub struct Folder {
    pub path: String,
    pub check: Option<Oracle>,
    pub groups: Vec<Group>,
}

#[derive(Debug, Default, Serialize)]
pub struct Outcome {
    pub folders: Vec<Folder>,
    pub stopped: Option<String>,
    pub not_scanned: Vec<String>,
}

pub trait Screen {
    fn line(&mut self, text: &str);
    fn progress(&mut self, text: &str);
}

pub fn run(http: &mut Client, seed: u64, set: &Settings, lists: &Lists, screen: &mut dyn Screen) -> Outcome {
    let mut out = Outcome::default();
    let mut todo = VecDeque::from([(set.folder.clone(), 0)]);
    if let Err(stop) = work(http, &mut Rng(seed.max(1)), set, lists, screen, &mut out, &mut todo) {
        out.stopped = Some(stop.to_string());
    }
    out.not_scanned = todo.into_iter().map(|(f, _)| f).collect();
    out
}

fn work(http: &mut Client, rng: &mut Rng, set: &Settings, lists: &Lists, screen: &mut dyn Screen,
        out: &mut Outcome, todo: &mut VecDeque<(String, u32)>) -> Result<(), Stop> {
    let mut words = Words::new();
    for s in set.folder.split('/').filter(|s| !s.is_empty()) {
        words.add(s, "address you gave");
    }
    if !set.check_only {
        for p in &set.learn {
            let n = words.path(p).map_err(Stop::Other)?;
            screen.line(&format!("[*] Read {n} file(s) from {}", p.display()));
        }
        if set.pages > 0 {
            let n = words.pages(http, &set.folder, set.pages)?;
            screen.line(&format!("[*] Read {n} page(s) of the site"));
        }
        words.add_remainders(&lists.names);
        screen.line(&format!("[*] {} words learned", words.all().len()));
    }

    let mut checker = Checker::default();
    while let Some((folder, depth)) = todo.front().cloned() {
        screen.line(&format!("\n[*] {}{folder}", http.origin()));
        let found = Oracle::find(http, rng, &folder, &set.methods)?;
        todo.pop_front();
        out.folders.push(Folder { path: folder.clone(), check: found.clone(), groups: vec![] });
        let Some(mut oracle) = found else {
            screen.line("[-] No difference seen: not vulnerable, or no short names in this folder");
            if depth == 0 && set.methods.iter().any(|m| m == "OPTIONS") {
                screen.line("    OPTIONS may be blocked. You can also try: --method TRACE --method DEBUG");
            }
            continue;
        };
        screen.line(&format!("[+] VULNERABLE  {} ...{}  name exists = {}, made-up name = {}",
            oracle.method, oracle.tail, oracle.hit_status(), oracle.miss_status()));
        if set.check_only {
            continue;
        }

        let start = if depth == 0 { set.start.as_str() } else { "" };
        let mut show = |e: Event| match e {
            Event::Prefix(p, n) => screen.progress(&format!("{p}...  {n} requests")),
            Event::Name(s) => screen.line(&format!("[+] {}", s.text())),
        };
        let (shorts, stop) = enumerate::run(&mut oracle, http, rng,
            enumerate::Settings { start, number: set.number, special: set.special, show: &mut show });
        let here = out.folders.last_mut().expect("just added");
        here.check = Some(oracle);
        for s in shorts {
            let same = here.groups.iter_mut().find(|g| s.complete && g.shorts[0].complete && g.base() == s.base && g.ext() == s.ext);
            match same {
                Some(g) => g.shorts.push(s),
                None => here.groups.push(Group { shorts: vec![s], full: vec![], tried: 0, possible: vec![], seen: HashSet::new() }),
            }
        }
        if let Some(stop) = stop {
            return Err(stop);
        }
        if here.groups.is_empty() {
            screen.line("[-] No short names found with these settings");
            continue;
        }

        screen.line("[*] Guessing full names");
        // Hash names first: they are solved without many requests and explain their neighbours.
        here.groups.sort_by_key(|g| !crate::shortname::may_be_hash(g.base()));
        // A name found late can explain an earlier one, so repeat while something new turns up.
        let mut limit = set.guesses;
        // One file has one short name, so a confirmed name cannot belong to a second group.
        let mut used = HashSet::new();
        loop {
            let mut news = false;
            for g in here.groups.iter_mut().filter(|g| g.open() && g.shorts[0].complete) {
                let list = guess::make(g.base(), g.ext(), &words, lists, set.guesses);
                let limit = if g.hidden() { limit.min(HIDDEN_GUESSES) } else { limit };
                news |= try_names(http, rng, set, &mut checker, screen, &folder, g, list, limit, &mut used, &mut words)?;
            }
            limit += EXTRA;
            words.add_remainders(&lists.names);
            if !news {
                break;
            }
        }

        if let (Some(cmd), true) = (&set.ai, set.confirm) {
            let open: Vec<&Short> = here.groups.iter().filter(|g| g.open() && g.shorts[0].complete).map(|g| &g.shorts[0]).collect();
            let known: Vec<String> = here.groups.iter().flat_map(|g| g.full.iter().map(|f| f.name.clone())).collect();
            if !open.is_empty() {
                match crate::ai::ask(cmd, &crate::ai::prompt(&open, &known, &words), set.ai_yes) {
                    Err(e) => screen.line(&format!("[!] AI guessing did not work: {e}")),
                    Ok(names) => {
                        for g in here.groups.iter_mut().filter(|g| g.open() && g.shorts[0].complete) {
                            let list = guess::from_names(&names, g.base(), g.ext(), lists);
                            try_names(http, rng, set, &mut checker, screen, &folder, g, list, usize::MAX, &mut used, &mut words)?;
                        }
                    }
                }
            }
        }

        for g in &here.groups {
            if g.open() {
                let left = g.shorts.len() - g.full.len();
                screen.line(&format!("[?] {:<16} {left} name(s) not resolved after {} guesses{}", g.text(), g.tried,
                    if g.hidden() { "  (IIS hides this file type)" } else { "" }));
                if !g.possible.is_empty() {
                    screen.line(&format!("      possible, the server does not show it: {}", g.likely()));
                }
            }
            for f in &g.full {
                let skip = set.skip.iter().any(|s| s.eq_ignore_ascii_case(&f.name));
                if f.proof.is_folder && depth < set.depth && !skip {
                    todo.push_back((format!("{folder}{}/", crate::http::encode(&f.name)), depth + 1));
                }
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn try_names(http: &mut Client, rng: &mut Rng, set: &Settings, checker: &mut Checker, screen: &mut dyn Screen,
             folder: &str, g: &mut Group, list: Vec<Guess>, limit: usize, used: &mut HashSet<String>, words: &mut Words) -> Result<bool, Stop> {
    let mut news = false;
    if !set.confirm {
        g.possible = list.into_iter().take(20).collect();
        let best: Vec<&str> = g.possible.iter().take(5).map(|x| x.name.as_str()).collect();
        screen.line(&format!("[?] {:<16} could be: {}", g.text(), best.join(", ")));
        return Ok(false);
    }
    for guess in list {
        if !g.open() || g.tried >= limit {
            break;
        }
        let key = guess.name.to_lowercase();
        if used.contains(&key) || !g.seen.insert(key.clone()) {
            continue;
        }
        g.tried += 1;
        screen.progress(&format!("{} = {}?  guess {}, {} requests", g.text(), guess.name, g.tried, http.sent));
        match checker.check(http, rng, folder, &guess)? {
            Some(proof) => {
                used.insert(key);
                screen.line(&format!("[+] {:<16} -> {}   CONFIRMED ({}, made-up name {}){}", g.text(), guess.name,
                    proof.status, proof.control_status, if proof.down { "  this application is down" } else { "" }));
                screen.line(&format!("      {}: {}", guess.level, guess.why));
                words.add(&guess.name, &format!("found: {folder}{}", guess.name));
                g.full.push(FullName { name: guess.name, level: guess.level, why: guess.why, guess_number: g.tried, proof });
                news = true;
            }
            None if (g.hidden() || !checker.clear) && g.possible.len() < 20 => g.possible.push(guess),
            None => {}
        }
    }
    Ok(news)
}
