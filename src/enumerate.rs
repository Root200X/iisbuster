//! Reads the short names letter by letter.
use crate::http::{Client, Stop};
use crate::oracle::{Oracle, Rng};
use serde::Serialize;
use std::collections::HashMap;

const NORMAL: &str = "ETAOINSRHLDCUMFPGWYBVKXJQZ0123456789_-";
const SPECIAL: &str = "()'!$@&^{}#%`";
const EXT: &str = "ASPCXTHMLBKDJZIGFRENOVWUYQ0123456789_";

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
    pub number: u32,
    pub special: bool,
    /// Called for every finished name and every new prefix.
    pub show: &'a mut dyn FnMut(Event),
}

pub enum Event<'a> { Prefix(&'a str, u64), Name(&'a Short) }

struct Walk<'a, 'b> {
    o: &'a mut Oracle,
    http: &'a mut Client,
    rng: &'a mut Rng,
    set: Settings<'b>,
    ext_first: HashMap<u32, Vec<char>>,
    ext_any: HashMap<u32, Vec<char>>,
    found: Vec<Short>,
}

/// On a stop, the names found so far come back together with the reason.
pub fn run(o: &mut Oracle, http: &mut Client, rng: &mut Rng, set: Settings) -> (Vec<Short>, Option<Stop>) {
    let mut w = Walk { o, http, rng, set, ext_first: HashMap::new(), ext_any: HashMap::new(), found: vec![] };
    let stop = w.start().err();
    (w.found, stop)
}

impl Walk<'_, '_> {
    fn ask(&mut self, pattern: &str, why: &str) -> Result<bool, Stop> {
        self.o.ask(self.http, pattern, why)
    }

    fn start(&mut self) -> Result<(), Stop> {
        let start: String = self.set.start.to_uppercase().chars().take(6).collect();
        let n = self.set.number;
        if !self.ask(&format!("{start}*~{n}*"), "does any name start like this")? {
            return Ok(());
        }
        // Ask once which characters appear at all. That saves most of the later requests.
        let mut letters = vec![];
        if start.chars().count() < 6 {
            let mut all: Vec<char> = NORMAL.chars().collect();
            if self.set.special {
                all.extend(SPECIAL.chars());
            }
            for c in all {
                if self.ask(&format!("{start}*{c}*~{n}*"), "which characters are used")? {
                    letters.push(c);
                }
            }
        }
        self.name(&start, &letters)
    }

    fn name(&mut self, prefix: &str, letters: &[char]) -> Result<(), Stop> {
        let n = self.set.number;
        (self.set.show)(Event::Prefix(prefix, self.http.sent));
        let len = prefix.chars().count();
        if len == 6 {
            return self.finish(prefix, true);
        }
        let whole = len > 0 && self.ask(&format!("{prefix}~{n}*"), "is the name complete")?;
        if whole {
            self.finish(prefix, true)?;
        }
        let mut deeper = false;
        for &c in letters {
            let next = format!("{prefix}{c}");
            if self.ask(&format!("{next}*~{n}*"), "next letter")? {
                deeper = true;
                self.name(&next, letters)?;
            }
        }
        if !whole && !deeper && len > 0 {
            self.finish(prefix, false)?;
        }
        Ok(())
    }

    fn finish(&mut self, base: &str, complete: bool) -> Result<(), Stop> {
        let first = self.set.number;
        if !complete {
            self.add(Short { base: base.into(), number: first, ext: String::new(), complete });
            return Ok(());
        }
        if !self.o.question_mark {
            self.try_question_mark(base)?;
        }
        for n in first..=9 {
            if n > first && !self.ask(&format!("{base}~{n}*"), "is there one more with the same letters")? {
                break;
            }
            self.endings(base, n)?;
        }
        Ok(())
    }

    /// `ABCDE?~1*` must match ABCDEF~1 and the same with made-up letters must not.
    fn try_question_mark(&mut self, base: &str) -> Result<(), Stop> {
        let n = self.set.number;
        let len = base.chars().count();
        let cut: String = base.chars().take(len - 1).collect();
        let wrong = format!("{}?~{n}*", self.rng.letters(len.max(2) - 1));
        self.o.question_mark = self.ask(&format!("{cut}?~{n}*"), "does ? work")? && !self.ask(&wrong, "does ? work")?;
        Ok(())
    }

    fn endings(&mut self, base: &str, n: u32) -> Result<(), Stop> {
        let start: String = self.set.start.to_uppercase().chars().take(6).collect();
        if !self.ext_first.contains_key(&n) {
            let mut v = vec![];
            for c in EXT.chars() {
                if self.ask(&format!("{start}*~{n}.{c}*"), "which endings are used")? {
                    v.push(c);
                }
            }
            self.ext_first.insert(n, v);
        }
        let firsts = self.ext_first[&n].clone();
        let before = self.found.len();
        for c in firsts {
            if self.ask(&format!("{base}~{n}.{c}*"), "ending")? {
                self.ending(base, n, &c.to_string(), &start)?;
            }
        }
        let none = self.found.len() == before;
        if none || (self.o.question_mark && self.ask(&format!("{base}~{n}?"), "is there also one without an ending")?) {
            self.add(Short { base: base.into(), number: n, ext: String::new(), complete: true });
        }
        Ok(())
    }

    fn ending(&mut self, base: &str, n: u32, ext: &str, start: &str) -> Result<(), Stop> {
        let short = |ext: &str| Short { base: base.into(), number: n, ext: ext.into(), complete: true };
        if ext.len() == 3 {
            self.add(short(ext));
            return Ok(());
        }
        if !self.ext_any.contains_key(&n) {
            let mut v = vec![];
            for c in EXT.chars() {
                if self.ask(&format!("{start}*~{n}.*{c}*"), "which letters are used in endings")? {
                    v.push(c);
                }
            }
            self.ext_any.insert(n, v);
        }
        let letters = self.ext_any[&n].clone();
        let mut deeper = false;
        for c in letters {
            let next = format!("{ext}{c}");
            if self.ask(&format!("{base}~{n}.{next}*"), "next letter of the ending")? {
                deeper = true;
                self.ending(base, n, &next, start)?;
            }
        }
        // `.CS?` would also match .CSS, so a .CS next to a .CSS with the same start stays hidden.
        if !deeper {
            self.add(short(ext));
        }
        Ok(())
    }

    fn add(&mut self, s: Short) {
        if !self.found.contains(&s) {
            (self.set.show)(Event::Name(&s));
            self.found.push(s);
        }
    }
}
