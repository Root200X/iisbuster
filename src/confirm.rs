//! Checks guesses: a name counts only when the server treats it differently from made-up names.
//!
//! Best way: `NAME::$DATA/~1.rem`. It has no wildcard and only asks whether the name exists. The file is
//! not opened, no page runs, and it also works for hidden file types and inside `bin` or `App_Data`.
//! If a server does not answer to it, HEAD requests are compared with those for made-up names.
use crate::http::{encode, is_down, Answer, Ask, Client, Stop};
use crate::oracle::{split, Oracle, Rng};
use serde::Serialize;
use std::collections::HashMap;

/// Names that are often there. One of them is enough to find out whether the best way works.
const OFTEN: [&str; 12] = [
    "web.config",
    "default.aspx",
    "bin",
    "default.htm",
    "index.html",
    "iisstart.htm",
    "aspnet_client",
    "images",
    "global.asax",
    "favicon.ico",
    "robots.txt",
    "index.htm",
];
/// How many names found with HEAD are used for another try.
const LATER_TRIES: u32 = 2;

#[derive(Debug, Clone, Serialize)]
pub struct Proof {
    pub method: String,
    pub path: String,
    pub status: u16,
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

pub struct Checker {
    /// Folder as the short-name check used it, for example `/app/bin::$INDEX_ALLOCATION/`.
    folder: String,
    method: String,
    exact: Option<Oracle>,
    later: u32,
    /// What made-up names get, per beginning and ending. None = the answers were not stable.
    normal: HashMap<String, Option<(String, Look)>>,
    /// False when "no proof" does not mean "wrong name".
    pub clear: bool,
}

impl Checker {
    /// `real` are folders and names that exist for sure.
    pub fn new(http: &Client, rng: &mut Rng, folder: &str, method: &str, real: &[(String, String)]) -> Result<Checker, Stop> {
        let mut known: Vec<(String, String)> = vec![];
        // The folder itself exists. Nothing else outside of it is asked for.
        let own = folder.trim_end_matches('/').trim_end_matches("::$INDEX_ALLOCATION");
        if let Some((above, name)) = own.rsplit_once('/').filter(|(_, n)| !n.is_empty()) {
            known.push((format!("{above}/"), name.to_string()));
        }
        known.extend(real.iter().filter(|(f, _)| f.eq_ignore_ascii_case(folder)).take(3).cloned());
        known.extend(OFTEN.map(|n| (folder.to_string(), n.to_string())));
        let mut exact = Oracle::find_exact(http, rng, folder, method, &known)?;
        // Folders such as bin only answer in this form.
        if exact.is_none() && !own.is_empty() && !folder.contains("::$") {
            exact = Oracle::find_exact(http, rng, &format!("{own}::$INDEX_ALLOCATION/"), method, &known[..1])?;
        }
        Ok(Checker {
            folder: exact.as_ref().map_or(folder, |o| &o.folder).into(),
            method: method.into(),
            clear: exact.is_some(),
            exact,
            later: 0,
            normal: HashMap::new(),
        })
    }

    pub fn exact(&self) -> Option<&Oracle> {
        self.exact.as_ref()
    }

    /// Which of these names exist? The answers come in the same order.
    pub fn check(&mut self, http: &Client, rng: &mut Rng, names: &[String]) -> Result<Vec<Option<Proof>>, Stop> {
        let Some(o) = &mut self.exact else {
            return names.iter().map(|n| self.check_head(http, rng, n)).collect();
        };
        let hits = o.ask_many(http, names, "guess")?;
        hits.into_iter().zip(names).map(|(hit, name)| if hit { proof(o, http, rng, name) } else { Ok(None) }).collect()
    }

    fn check_head(&mut self, http: &Client, rng: &mut Rng, name: &str) -> Result<Option<Proof>, Stop> {
        let path = |name: &str| format!("{}{}", self.folder, encode(name));
        let head = |name: &str, why: &str, replay: bool| http.get_any(&Ask { method: "HEAD", path: path(name), vary: name, why, replay });
        let up = |a: Answer| if is_down(a.status) { Err(Stop::Down(a.status)) } else { Ok(a) };
        let (stem, ext) = split(name);
        let start: String = stem.chars().take(6).collect();
        let key = format!("{start}|{ext}").to_lowercase();
        if !self.normal.contains_key(&key) {
            let (a, b) = (format!("{start}{}{ext}", rng.letters(7)), format!("{start}{}{ext}", rng.letters(7)));
            let la = look(&up(head(&a, "control: made-up name", true)?)?, &a);
            let lb = look(&up(head(&b, "control: made-up name", true)?)?, &b);
            self.normal.insert(key.clone(), (la == lb).then_some((a, la)));
        }
        self.clear = matches!(&self.normal[&key], Some((_, (404, _))));
        let Some((control, normal)) = self.normal[&key].clone() else { return Ok(None) };

        let a = head(name, "guess", true)?;
        let seen = look(&a, name);
        if seen == normal || matches!(a.status, 400 | 405 | 414 | 501) {
            return Ok(None);
        }
        // The same word with extra letters must look like a made-up name. Otherwise a filter reacts to the word.
        let near = format!("{stem}{}{ext}", rng.letters(3));
        if look(&up(head(&near, "control: guess with extra letters", true)?)?, &near) != normal {
            return Ok(None);
        }
        if look(&head(name, "guess, second time", false)?, name) != seen {
            return Ok(None);
        }
        let proof = Proof {
            method: "HEAD".into(),
            path: path(name),
            status: a.status,
            control_path: path(&control),
            control_status: normal.0,
            is_folder: (300..400).contains(&seen.0) && seen.1.ends_with("{}/"),
            down: is_down(a.status),
        };
        // Now one name is certain, so the better way can be tried again.
        if self.later < LATER_TRIES && !proof.down {
            self.later += 1;
            self.exact = Oracle::find_exact(http, rng, &self.folder, &self.method, &[(self.folder.clone(), name.to_string())])?;
        }
        Ok(Some(proof))
    }
}

/// The name matched. Now rule out other reasons and find out whether it is a folder.
fn proof(o: &mut Oracle, http: &Client, rng: &mut Rng, name: &str) -> Result<Option<Proof>, Stop> {
    let (stem, ext) = split(name);
    // A filter that reacts to the word or to a character such as + also reacts to this one.
    let near = format!("{stem}{}{ext}", rng.letters(3));
    if o.ask(http, &near, "control: guess with extra letters")? {
        return Ok(None);
    }
    let again = http.get(&Ask { method: &o.method, path: o.path(name), vary: name, why: "guess, second time", replay: false })?;
    if again.status != o.hit_status() {
        return Ok(None);
    }
    // A file cannot be opened as a folder, so a file gives the "exists" answer here and a folder the other one.
    let as_folder = format!("{}{}::$INDEX_ALLOCATION/~1.rem", o.folder, encode(name));
    let kind = http.get(&Ask { method: &o.method, path: as_folder, vary: name, why: "is it a folder", replay: true })?;
    let is_folder = kind.status == o.miss_status();
    let mut down = false;
    if is_folder {
        let path = format!("{}{}", o.folder, encode(name));
        down = is_down(http.get_any(&Ask { method: "HEAD", path, vary: name, why: "does this folder answer", replay: true })?.status);
        if down {
            // Does the rest still work? Otherwise this stops the scan.
            o.ask(http, &rng.letters(9), "is only this application down")?;
        }
    }
    Ok(Some(Proof {
        method: o.method.clone(),
        path: o.path(name),
        status: o.hit_status(),
        control_path: o.path(&near),
        control_status: o.miss_status(),
        is_folder,
        down,
    }))
}
