//! Runs the steps for a folder and then for the folders found in it.
use crate::confirm::{Checker, Proof};
use crate::enumerate::{self, Event, Short};
use crate::guess::{self, Guess, Known, Lists};
use crate::http::{encode, Client, Stop};
use crate::learn::Words;
use crate::oracle::{Oracle, Rng};
use crate::shortname::{fits, may_be_hash, short_form};
use serde::Serialize;
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;

/// IIS answers 404 for these even when they exist. Only the exact check can confirm them, so without it
/// more than a few guesses are wasted.
const HIDDEN: [&str; 24] = [
    "ASA", "ASC", "MAS", "SKI", "BRO", "SIT", "CON", "CS", "CSP", "VB", "VBP", "LIC", "RES", "MDB", "LDB", "MDF", "LDF", "EXC", "BAK",
    "OLD", "ORI", "SQL", "INC", "INI",
];
const HIDDEN_GUESSES: usize = 20;
/// Every name gets a few guesses first, because each name that is found helps with the others.
const ROUNDS: [usize; 4] = [40, 120, 280, usize::MAX];
/// Extra guesses in every later round, when newly found names give new ideas.
const EXTRA: usize = 30;
/// Names without a short name that are tried in subfolders.
const PLAIN_BELOW: usize = 30;
/// Folders that belong to IIS itself and hold nothing about the site.
const BORING: [&str; 1] = ["aspnet_client"];

pub struct Settings {
    pub folder: String,
    pub start: String,
    pub methods: Vec<String>,
    pub special: bool,
    pub thorough: bool,
    pub depth: u32,
    pub guesses: usize,
    pub plain: usize,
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
    pub fn hidden(&self) -> bool {
        HIDDEN.contains(&self.ext())
    }
    pub fn open(&self) -> bool {
        self.full.len() < self.shorts.len()
    }
    fn base(&self) -> &str {
        &self.shorts[0].base
    }
    fn ext(&self) -> &str {
        &self.shorts[0].ext
    }
}

#[derive(Debug, Serialize)]
pub struct Folder {
    pub path: String,
    pub check: Option<Oracle>,
    /// The server confirms full names with the exact check, also for hidden file types.
    pub exact: bool,
    /// The folder as it was asked for, when that is not the normal form.
    #[serde(skip)]
    form: Option<String>,
    pub groups: Vec<Group>,
    /// Names without a ~1 short name.
    pub plain: Vec<FullName>,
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

/// What every step of a scan needs.
struct Scan<'a> {
    http: &'a Client,
    rng: Rng,
    set: &'a Settings,
    lists: &'a Lists,
    words: Words,
    screen: &'a mut dyn Screen,
}

pub fn run(http: &Client, seed: u64, set: &Settings, lists: &Lists, screen: &mut dyn Screen) -> Outcome {
    let mut out = Outcome::default();
    let mut todo = VecDeque::from([(set.folder.clone(), 0)]);
    let mut scan = Scan { http, rng: Rng(seed.max(1)), set, lists, words: Words::new(), screen };
    if let Err(stop) = scan.all(&mut out, &mut todo) {
        out.stopped = Some(stop.to_string());
    }
    out.not_scanned = todo.into_iter().map(|(f, _)| f).collect();
    out
}

fn known<'a>(words: &'a Words, lists: &Lists, groups: &[Group]) -> Known<'a> {
    let bases: Vec<&str> = groups.iter().filter(|g| g.shorts[0].complete).map(Group::base).collect();
    Known::new(words, lists, &bases)
}

impl Scan<'_> {
    fn all(&mut self, out: &mut Outcome, todo: &mut VecDeque<(String, u32)>) -> Result<(), Stop> {
        self.learn()?;
        while let Some((folder, depth)) = todo.front().cloned() {
            self.screen.line(&format!("\n[*] {}{folder}", self.http.origin()));
            let found = Oracle::find(self.http, &mut self.rng, &folder, &self.set.methods, self.set.thorough)?;
            todo.pop_front();
            out.folders.push(Folder { path: folder, check: found, exact: false, form: None, groups: vec![], plain: vec![] });
            let here = out.folders.last_mut().expect("just added");
            self.folder(here, depth)?;
            if depth < self.set.depth {
                let base = here.form.as_ref().unwrap_or(&here.path);
                for f in here.groups.iter().flat_map(|g| &g.full).chain(&here.plain) {
                    let skip = self.set.skip.iter().map(String::as_str).chain(BORING).any(|s| s.eq_ignore_ascii_case(&f.name));
                    if f.proof.is_folder && !f.proof.down && !skip {
                        todo.push_back((format!("{base}{}/", encode(&f.name)), depth + 1));
                    }
                }
            }
        }
        Ok(())
    }

    fn learn(&mut self) -> Result<(), Stop> {
        for s in self.set.folder.split('/').filter(|s| !s.is_empty()) {
            self.words.add(s, "address you gave");
        }
        if self.set.check_only {
            return Ok(());
        }
        for p in &self.set.learn {
            let n = self.words.path(p).map_err(Stop::Other)?;
            self.screen.line(&format!("[*] Read {n} file(s) from {}", p.display()));
        }
        if self.set.pages > 0 {
            let n = self.words.pages(self.http, &self.set.folder, self.set.pages)?;
            self.screen.line(&format!("[*] Read {n} page(s) of the site"));
        }
        self.words.add_remainders(&self.lists.names);
        self.screen.line(&format!("[*] {} words learned", self.words.all().len()));
        Ok(())
    }

    fn folder(&mut self, here: &mut Folder, depth: u32) -> Result<(), Stop> {
        if let Some(o) = &here.check {
            self.screen.line(&format!(
                "[+] VULNERABLE  {} ...{}  name exists = {}, made-up name = {}",
                o.method,
                o.tail,
                o.hit_status(),
                o.miss_status()
            ));
        } else {
            self.screen.line("[-] No difference seen: not vulnerable, or no short names in this folder");
            if depth == 0 && !self.set.thorough {
                self.screen.line("    A filter may hide it. --thorough tries every known request form");
            }
        }
        if self.set.check_only {
            return Ok(());
        }
        let mut long = vec![];
        here.form = here.check.as_ref().map(|o| o.folder.clone());
        if let Some(oracle) = &mut here.check {
            let start = if depth == 0 { self.set.start.as_str() } else { "" };
            let screen = &mut self.screen;
            let mut show = |e: Event| match e {
                Event::Progress(p, n) => screen.progress(&format!("{p}  ({n} requests)")),
                Event::Name(s) => screen.line(&format!("[+] {}", s.text())),
                Event::Long(n) => screen.line(&format!("[+] {n}   read completely")),
            };
            let settings = enumerate::Settings { start, special: self.set.special, show: &mut show };
            let (found, stop) = enumerate::run(oracle, self.http, &mut self.rng, settings);
            for s in found.shorts {
                let same = here.groups.iter_mut().find(|g| s.complete && g.shorts[0].complete && g.base() == s.base && g.ext() == s.ext);
                match same {
                    Some(g) => g.shorts.push(s),
                    None => here.groups.push(Group { shorts: vec![s], full: vec![], tried: 0, possible: vec![], seen: HashSet::new() }),
                }
            }
            long = found.long;
            if let Some(stop) = stop {
                return Err(stop);
            }
        }
        self.full_names(here, depth, long)
    }

    fn full_names(&mut self, here: &mut Folder, depth: u32, long: Vec<String>) -> Result<(), Stop> {
        if !self.set.confirm {
            let known = known(&self.words, self.lists, &here.groups);
            for g in here.groups.iter_mut().filter(|g| g.shorts[0].complete) {
                g.possible = guess::make(g.base(), g.ext(), &known, self.lists, self.set.guesses).into_iter().take(20).collect();
                let best: Vec<&str> = g.possible.iter().take(5).map(|x| x.name.as_str()).collect();
                self.screen.line(&format!("[?] {:<16} could be: {}", g.text(), best.join(", ")));
            }
            return Ok(());
        }
        let (path, method) = here.check.as_ref().map_or((here.path.as_str(), "OPTIONS"), |o| (o.folder.as_str(), o.method.as_str()));
        let mut checker = Checker::new(self.http, &mut self.rng, path, method, &self.words.real)?;
        // One file has one short name, so a confirmed name cannot belong to a second group.
        let mut used = HashSet::new();
        if let Some(o) = checker.exact() {
            here.form = Some(o.folder.clone());
            self.screen.line(&format!("[+] Full names can be checked without opening the files: {} NAME{}", o.method, o.tail));
        }
        if let Some(o) = &here.check {
            self.read_completely(o, &mut here.groups, &mut checker, long, &mut used)?;
        }
        if checker.exact().is_some() && self.set.plain > 0 && self.set.start.is_empty() {
            self.plain(here, depth, &mut checker, &mut used)?;
        }
        if !here.groups.is_empty() {
            self.screen.line("[*] Guessing full names");
        }
        // Hash names first: they are solved without many requests and explain their neighbours.
        here.groups.sort_by_key(|g| !may_be_hash(g.base()));
        // A name found late can explain an earlier one, so repeat while something new turns up.
        let mut limit = self.set.guesses;
        for round in 0.. {
            let limit_now = ROUNDS.get(round).map_or(limit, |r| limit.min(*r));
            let mut news = false;
            for i in 0..here.groups.len() {
                if !here.groups[i].open() || !here.groups[i].shorts[0].complete {
                    continue;
                }
                let known = known(&self.words, self.lists, &here.groups);
                let g = &mut here.groups[i];
                let list = guess::make(g.base(), g.ext(), &known, self.lists, self.set.guesses);
                let limit = if g.hidden() && checker.exact().is_none() { limit_now.min(HIDDEN_GUESSES) } else { limit_now };
                news |= self.try_names(&mut checker, g, list, limit, &mut used)?;
            }
            self.words.add_remainders(&self.lists.names);
            if round >= ROUNDS.len() - 1 {
                limit += EXTRA;
                if !news {
                    break;
                }
            }
        }
        self.ask_ai(here, &mut checker, &mut used)?;
        here.exact = checker.exact().is_some();
        for g in here.groups.iter().filter(|g| g.open()) {
            let hidden = if g.hidden() && !here.exact { "  (IIS hides this file type)" } else { "" };
            let left = g.shorts.len() - g.full.len();
            self.screen.line(&format!("[?] {:<16} {left} name(s) not resolved after {} guesses{hidden}", g.text(), g.tried));
            if !g.possible.is_empty() {
                self.screen.line(&format!("      possible, the server does not show it: {}", g.likely()));
            }
        }
        Ok(())
    }

    /// Long names with `~` and a digit were read letter by letter. They only need their short name.
    fn read_completely(
        &mut self,
        o: &Oracle,
        groups: &mut [Group],
        checker: &mut Checker,
        long: Vec<String>,
        used: &mut HashSet<String>,
    ) -> Result<(), Stop> {
        for name in long {
            self.words.add(&name, "read letter by letter");
            let Some(g) = groups.iter_mut().find(|g| g.open() && g.shorts[0].complete && fits(&name, g.base(), g.ext())) else { continue };
            let proof = checker.check(self.http, &mut self.rng, std::slice::from_ref(&name))?.remove(0).unwrap_or_else(|| Proof {
                method: o.method.clone(),
                path: o.path(&name),
                status: o.hit_status(),
                control_path: o.path(&o.control),
                control_status: o.miss_status(),
                is_folder: false,
                down: false,
            });
            used.insert(name.to_lowercase());
            g.full.push(FullName {
                name,
                level: "read",
                why: "the name contains ~ and a digit, so all letters could be read".into(),
                guess_number: 0,
                proof,
            });
        }
        Ok(())
    }

    /// `bin` or `users.txt` have no ~1 name, so they are asked for directly.
    fn plain(&mut self, here: &mut Folder, depth: u32, checker: &mut Checker, used: &mut HashSet<String>) -> Result<(), Stop> {
        // With short names, everything that has one was already seen.
        let wanted = |n: &str| here.check.is_none() || !short_form(n).has_tilde;
        let mut list: Vec<(String, String)> = self.lists.plain.iter().map(|n| (n.clone(), "often used name".to_string())).collect();
        let max = if depth > 0 { PLAIN_BELOW.min(self.set.plain) } else { self.set.plain };
        list.truncate(max);
        let mut learned: Vec<_> = self.words.all().iter().filter(|w| !w.part && w.text.len() > 2).collect();
        learned.sort_by_key(|w| std::cmp::Reverse(w.times));
        list.extend(learned.into_iter().map(|w| (w.text.clone(), format!("word from {}", w.from))));
        if here.check.is_none() && depth == 0 {
            list.extend(self.lists.names.iter().map(|n| (n.clone(), "list of names".to_string())));
        }
        let mut seen = HashSet::new();
        list.retain(|(n, _)| wanted(n) && seen.insert(n.to_lowercase()));
        list.truncate(max);
        self.screen.line(&format!("[*] Asking for {} names that have no ~1 name", list.len()));
        for (i, part) in list.chunks(self.http.threads() * 4).enumerate() {
            self.screen.progress(&format!("{} ...  ({} requests)", part[0].0, self.http.sent()));
            let names: Vec<String> = part.iter().map(|(n, _)| n.clone()).collect();
            let proofs = checker.check(self.http, &mut self.rng, &names)?;
            for (j, ((name, why), proof)) in part.iter().zip(proofs).enumerate() {
                let Some(proof) = proof else { continue };
                self.screen.line(&format!(
                    "[+] {name}{}   CONFIRMED ({}, made-up name {})",
                    if proof.is_folder { "/" } else { "" },
                    proof.status,
                    proof.control_status
                ));
                used.insert(name.to_lowercase());
                self.words.add(name, &format!("found: {}{name}", here.path));
                let guess_number = i * self.http.threads() * 4 + j + 1;
                here.plain.push(FullName { name: name.clone(), level: "list", why: why.clone(), guess_number, proof });
            }
        }
        Ok(())
    }

    fn ask_ai(&mut self, here: &mut Folder, checker: &mut Checker, used: &mut HashSet<String>) -> Result<(), Stop> {
        let Some(cmd) = &self.set.ai else { return Ok(()) };
        let open: Vec<&Short> = here.groups.iter().filter(|g| g.open() && g.shorts[0].complete).map(|g| &g.shorts[0]).collect();
        let known: Vec<String> = here.groups.iter().flat_map(|g| &g.full).chain(&here.plain).map(|f| f.name.clone()).collect();
        if open.is_empty() {
            return Ok(());
        }
        match crate::ai::ask(cmd, &crate::ai::prompt(&open, &known, &self.words), self.set.ai_yes) {
            Err(e) => self.screen.line(&format!("[!] AI guessing did not work: {e}")),
            Ok(names) => {
                for g in here.groups.iter_mut().filter(|g| g.open() && g.shorts[0].complete) {
                    let list = guess::from_names(&names, g.base(), g.ext(), self.lists);
                    self.try_names(checker, g, list, usize::MAX, used)?;
                }
            }
        }
        Ok(())
    }

    fn try_names(
        &mut self,
        checker: &mut Checker,
        g: &mut Group,
        list: Vec<Guess>,
        limit: usize,
        used: &mut HashSet<String>,
    ) -> Result<bool, Stop> {
        let mut news = false;
        let mut list = list.into_iter().filter(|x| !used.contains(&x.name.to_lowercase())).collect::<Vec<_>>().into_iter();
        while g.open() && g.tried < limit {
            // Several guesses at once are only cheap with the exact check. At a slow rate it is one after the other.
            let room = if checker.exact().is_some() { self.http.threads().min(limit - g.tried) } else { 1 };
            let seen = &mut g.seen;
            let part: Vec<Guess> = list.by_ref().filter(|x| seen.insert(x.name.to_lowercase())).take(room).collect();
            let Some(first) = part.first() else { break };
            self.screen.progress(&format!("{} = {}?  guess {}  ({} requests)", g.text(), first.name, g.tried + 1, self.http.sent()));
            let names: Vec<String> = part.iter().map(|x| x.name.clone()).collect();
            let proofs = checker.check(self.http, &mut self.rng, &names)?;
            for (guess, proof) in part.into_iter().zip(proofs) {
                g.tried += 1;
                match proof {
                    Some(proof) if g.open() => {
                        used.insert(guess.name.to_lowercase());
                        let down = if proof.down { "  this application is down" } else { "" };
                        self.screen.line(&format!(
                            "[+] {:<16} -> {}   CONFIRMED ({}, made-up name {}){down}",
                            g.text(),
                            guess.name,
                            proof.status,
                            proof.control_status
                        ));
                        self.screen.line(&format!("      {}: {}", guess.level, guess.why));
                        self.words.add(&guess.name, &format!("found: {}", guess.name));
                        g.full.push(FullName { name: guess.name, level: guess.level, why: guess.why, guess_number: g.tried, proof });
                        news = true;
                    }
                    Some(_) => {}
                    None if checker.exact().is_none() && (g.hidden() || !checker.clear) && g.possible.len() < 20 => g.possible.push(guess),
                    None => {}
                }
            }
        }
        if checker.exact().is_some() {
            g.possible.clear();
        }
        Ok(news)
    }
}
