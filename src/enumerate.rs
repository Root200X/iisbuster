//! Reads the short names, one letter position at a time for all names together.
use crate::http::{Client, Stop};
use crate::oracle::{Oracle, Rng};
use serde::Serialize;

const NORMAL: &str = "ETAOINSRHLDCUMFPGWYBVKXJQZ0123456789_-";
const SPECIAL: &str = "()'!$@&^{}#%`";
const EXT: &str = "ASPCXTHMLBKDJZIGFRENOVWUYQ0123456789_";
/// Letters of a long name. Windows ignores the case.
const LONG: &str = "ETAOINSRHLDCUMFPGWYBVKXJQZ0123456789_-. ()";
const LONGEST: usize = 80;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Short {
    pub base: String,
    pub number: u32,
    /// Up to 3 letters. Empty = folder or file without an ending.
    pub ext: String,
    /// False when the last letters could not be read.
    pub complete: bool,
}

impl Short {
    pub fn text(&self) -> String {
        let dot = if self.ext.is_empty() { "" } else { "." };
        format!("{}{}~{}{dot}{}", self.base, if self.complete { "" } else { "?" }, self.number, self.ext)
    }
}

pub struct Settings<'a> {
    pub start: &'a str,
    pub special: bool,
    /// Called for every finished name and for progress.
    pub show: &'a mut dyn FnMut(Event),
}

pub enum Event<'a> {
    Progress(&'a str, u64),
    Name(&'a Short),
    /// A complete long name that contains `~` and a digit.
    Long(&'a str),
}

#[derive(Default)]
pub struct Found {
    pub shorts: Vec<Short>,
    pub long: Vec<String>,
}

struct Walk<'a, 'b> {
    o: &'a mut Oracle,
    http: &'a Client,
    set: Settings<'b>,
    start: String,
    question_mark: bool,
    /// Digits that follow a `~` inside long names.
    long: Vec<u32>,
    found: Found,
}

/// On a stop, the names found so far come back together with the reason.
pub fn run(o: &mut Oracle, http: &Client, rng: &mut Rng, set: Settings) -> (Found, Option<Stop>) {
    let start = set.start.to_uppercase().chars().take(6).collect();
    let mut w = Walk { o, http, set, start, question_mark: false, long: vec![], found: Found::default() };
    let stop = w.all(rng).err();
    (w.found, stop)
}

impl Walk<'_, '_> {
    /// Keeps the items whose pattern matches something.
    fn keep<T>(&mut self, items: Vec<T>, pattern: impl Fn(&T) -> String, why: &str) -> Result<Vec<T>, Stop> {
        let patterns: Vec<String> = items.iter().map(pattern).collect();
        let hits = self.o.ask_many(self.http, &patterns, why)?;
        Ok(items.into_iter().zip(hits).filter(|(_, h)| *h).map(|(i, _)| i).collect())
    }

    fn progress(&mut self, text: &str) {
        (self.set.show)(Event::Progress(text, self.http.sent()));
    }

    fn all(&mut self, rng: &mut Rng) -> Result<(), Stop> {
        let start = self.start.clone();
        // Windows makes ~1 to ~4, older versions up to ~9.
        let mut numbers = self.keep((1..=4).collect(), |n| format!("{start}*~{n}*"), "which numbers are used")?;
        if numbers.contains(&4) {
            numbers.extend(self.keep((5..=9).collect(), |n| format!("{start}*~{n}*"), "which numbers are used")?);
        }
        let Some(&first) = numbers.first() else { return Ok(()) };
        let wrong = format!("{}?*~{first}*", rng.letters(5));
        self.question_mark =
            self.o.ask(self.http, &format!("{start}?*~{first}*"), "does ? work")? && !self.o.ask(self.http, &wrong, "does ? work")?;
        if self.question_mark {
            // A short name has at most 6 letters before the ~.
            let seven = format!("{start}{}", "?".repeat(7 - start.chars().count()));
            self.long = self.keep((0..=9).collect(), |d| format!("{seven}*~{d}*"), "long names with ~ and a digit")?;
        }
        for n in numbers {
            self.number(n)?;
        }
        self.long_names()
    }

    fn number(&mut self, n: u32) -> Result<(), Stop> {
        let start = self.start.clone();
        let from = start.chars().count();
        let mut done: Vec<(String, bool)> = vec![];
        let mut open = vec![start.clone()];
        let mut letters: Vec<char> = NORMAL.chars().chain(if self.set.special { SPECIAL } else { "" }.chars()).collect();
        if from < 6 {
            // Ask once which characters appear at all. That saves most of the later requests.
            letters = self.keep(letters, |c| format!("{start}*{c}*~{n}*"), "which characters are used")?;
        }
        for len in from..6 {
            self.progress(&format!("~{n}: {} name(s), letter {}", open.len(), len + 1));
            // One question for all names together, and only on a hit one for every name.
            let gap = "?".repeat(len - from);
            let ask = len > 0
                && (!self.question_mark || open.len() < 2 || self.o.ask(self.http, &format!("{start}{gap}~{n}*"), "do names end here")?);
            let whole = if ask { self.keep(open.clone(), |p| format!("{p}~{n}*"), "is the name complete")? } else { vec![] };
            // With several names it pays to ask which characters stand at this position.
            let mut here = letters.clone();
            if self.question_mark && len > from && open.len() > 2 {
                here = self.keep(here, |c| format!("{start}{gap}{c}*~{n}*"), "which characters stand here")?;
            }
            let tries: Vec<String> = open.iter().flat_map(|p| here.iter().map(move |c| format!("{p}{c}"))).collect();
            let next = self.keep(tries, |p| format!("{p}*~{n}*"), "next letter")?;
            for p in &open {
                if whole.contains(p) {
                    done.push((p.clone(), true));
                } else if len > 0 && !next.iter().any(|x| x.starts_with(p.as_str())) {
                    done.push((p.clone(), false));
                }
            }
            open = next;
        }
        done.extend(open.into_iter().map(|p| (p, true)));
        // A long name such as upload~31.txt also answers to ~3, but it is not a short name.
        if self.long.contains(&n) {
            done = self.keep(done, |(p, _)| format!("{p}~{n}*"), "is it a short name")?;
        }
        self.endings(n, done)
    }

    /// First all endings of the folder, then which name has which.
    fn endings(&mut self, n: u32, names: Vec<(String, bool)>) -> Result<(), Stop> {
        let start = self.start.clone();
        self.progress(&format!("~{n}: endings of {} name(s)", names.len()));
        let mut open: Vec<String> = self
            .keep(EXT.chars().collect(), |c| format!("{start}*~{n}.{c}*"), "which endings are used")?
            .into_iter()
            .map(String::from)
            .collect();
        let mut endings: Vec<String> = vec![];
        if !open.is_empty() {
            let letters = self.keep(EXT.chars().collect(), |c| format!("{start}*~{n}.*{c}*"), "which letters are used in endings")?;
            for _ in 0..2 {
                let tries: Vec<String> = open.iter().flat_map(|e| letters.iter().map(move |c| format!("{e}{c}"))).collect();
                let next = self.keep(tries, |e| format!("{start}*~{n}.{e}*"), "next letter of the endings")?;
                // A shorter ending can stand next to a longer one, such as .JS and .JSO, so it stays in the list.
                endings.append(&mut open);
                open = next;
            }
            endings.append(&mut open);
        }
        for (base, complete) in names {
            if !complete {
                self.add(Short { base, number: n, ext: String::new(), complete });
                continue;
            }
            let hits = self.keep(endings.clone(), |e| format!("{base}~{n}.{e}*"), "ending of this name")?;
            // Without a longer match the ending is finished. Otherwise only the exact name can tell.
            let (last, short): (Vec<String>, Vec<String>) =
                hits.iter().cloned().partition(|e| e.len() == 3 || !hits.iter().any(|h| h.len() > e.len() && h.starts_with(e.as_str())));
            let also = self.keep(short, |e| format!("{base}~{n}.{e}"), "is there also this shorter ending")?;
            let bare = last.is_empty() || self.o.ask(self.http, &format!("{base}~{n}"), "is there also one without an ending")?;
            for ext in last.into_iter().chain(also).chain(bare.then(String::new)) {
                self.add(Short { base: base.clone(), number: n, ext, complete: true });
            }
        }
        Ok(())
    }

    /// Long names with `~` and a digit in them can be read completely. Such files are often made by programs.
    fn long_names(&mut self) -> Result<(), Stop> {
        let start = self.start.clone();
        for d in self.long.clone() {
            let letters = self.keep(LONG.chars().collect(), |c| format!("{start}*{c}*~{d}*"), "which characters are used")?;
            let mut lefts = vec![];
            let mut open = vec![start.clone()];
            while !open.is_empty() && open[0].len() < LONGEST {
                let len = open[0].chars().count() + 1;
                self.progress(&format!("long names with ~{d}, letter {len}"));
                let pad = "?".repeat(7usize.saturating_sub(len));
                let tries: Vec<String> = open.iter().flat_map(|p| letters.iter().map(move |c| format!("{p}{c}"))).collect();
                open = self.keep(tries, |p| format!("{p}{pad}*~{d}*"), "next letter of the long name")?;
                if len >= 7 {
                    lefts.extend(self.keep(open.clone(), |p| format!("{p}~{d}*"), "is this the part before ~")?);
                }
            }
            for left in lefts {
                self.right_side(&format!("{left}~{d}"))?;
            }
        }
        Ok(())
    }

    fn right_side(&mut self, left: &str) -> Result<(), Stop> {
        let letters = self.keep(LONG.chars().collect(), |c| format!("{left}*{c}*"), "which characters follow")?;
        let mut open = vec![left.to_string()];
        while !open.is_empty() && open[0].len() < LONGEST {
            self.progress(&format!("{}...", open[0].to_lowercase()));
            let tries: Vec<String> = open.iter().flat_map(|p| letters.iter().map(move |c| format!("{p}{c}"))).collect();
            let next = self.keep(tries, |p| format!("{p}*"), "next letter of the long name")?;
            for p in &open {
                // `.*` also matches a name that ends here, so a dot without a letter behind it is dropped.
                let longer = next.iter().any(|x| x.starts_with(p.as_str()));
                if !p.ends_with('.') && (!longer || self.o.ask(self.http, p, "is the long name complete")?) {
                    let name = p.to_lowercase();
                    if !self.found.long.contains(&name) {
                        (self.set.show)(Event::Long(&name));
                        self.found.long.push(name);
                    }
                }
            }
            open = next;
        }
        Ok(())
    }

    fn add(&mut self, s: Short) {
        if !self.found.shorts.contains(&s) {
            (self.set.show)(Event::Name(&s));
            self.found.shorts.push(s);
        }
    }
}
