//! Checks guesses: a name counts only when the server treats it differently from made-up names.
use crate::guess::Guess;
use crate::http::{encode, is_down, Answer, Client, Stop};
use crate::oracle::Rng;
use serde::Serialize;
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize)]
pub struct Proof {
    pub method: String,
    pub path: String,
    pub status: u16,
    pub location: String,
    pub control_path: String,
    pub control_status: u16,
    pub is_folder: bool,
    /// The application behind the name answered 429/502/503/504 while its neighbours worked.
    pub down: bool,
}

type Look = (u16, String);

fn look(a: &Answer, name: &str) -> Look {
    let n = name.to_lowercase();
    let l = a.location.to_lowercase().replace(&encode(name).to_lowercase(), "{}").replace(&n, "{}");
    (a.status, l)
}

fn split(name: &str) -> (&str, &str) {
    name.rfind('.').filter(|&i| i > 0).map_or((name, ""), |i| (&name[..i], &name[i..]))
}

#[derive(Default)]
pub struct Checker {
    /// What made-up names get, per folder and ending. None = the answers were not stable.
    normal: HashMap<String, Option<(String, Look)>>,
    /// False when made-up names do not get a plain 404. Then "no proof" does not mean "wrong name".
    pub clear: bool,
}

impl Checker {
    /// Ok(None) = no proof that the name exists.
    pub fn check(&mut self, http: &mut Client, rng: &mut Rng, folder: &str, g: &Guess) -> Result<Option<Proof>, Stop> {
        let (stem, ext) = split(&g.name);
        let start: String = stem.chars().take(6).collect();
        let key = format!("{folder}|{}|{ext}", start.to_lowercase()).to_lowercase();
        let made_up = |rng: &mut Rng| format!("{start}{}{ext}", rng.letters(7));
        if !self.normal.contains_key(&key) {
            let (a, b) = (made_up(rng), made_up(rng));
            let la = look(&self.head(http, folder, &a, "control: made-up name")?, &a);
            let lb = look(&self.head(http, folder, &b, "control: made-up name")?, &b);
            self.normal.insert(key.clone(), (la == lb).then_some((a, la)));
        }
        self.clear = matches!(&self.normal[&key], Some((_, (404, _))));
        let Some((control_name, normal)) = self.normal[&key].clone() else { return Ok(None) };

        let path = format!("{folder}{}", encode(&g.name));
        let a = http.get_any("HEAD", &path, &g.name, "guess", true)?;
        let seen = look(&a, &g.name);
        if seen == normal || matches!(a.status, 400 | 405 | 414 | 501) {
            return Ok(None);
        }
        // The same word with extra letters must look like a made-up name. Otherwise a filter reacts to the word.
        let near = format!("{stem}{}{ext}", rng.letters(3));
        let n = http.get_any("HEAD", &format!("{folder}{}", encode(&near)), &near, "control: guess with extra letters", true)?;
        if is_down(n.status) {
            return Err(Stop::Down(n.status));
        }
        if look(&n, &near) != normal {
            return Ok(None);
        }
        let again = http.get_any("HEAD", &path, &g.name, "guess, second time", false)?;
        if look(&again, &g.name) != seen {
            return Ok(None);
        }
        Ok(Some(Proof {
            method: "HEAD".into(), path, status: a.status, location: a.location.clone(),
            control_path: format!("{folder}{}", encode(&control_name)), control_status: normal.0,
            is_folder: (300..400).contains(&a.status) && seen.1.ends_with("{}/"),
            down: is_down(a.status),
        }))
    }

    fn head(&self, http: &mut Client, folder: &str, name: &str, why: &str) -> Result<Answer, Stop> {
        http.get("HEAD", &format!("{folder}{}", encode(name)), name, why)
    }
}
