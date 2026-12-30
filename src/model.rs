//! A small word model: which words start a name, which words follow each other, and where names end.
//! It is counted from the list of common names at start-up, so more names in that list make it better.
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};

const START: u32 = 0;
const END: u32 = 1;
const NUMBER: u32 = 2;
/// Weight of the general word counts against the pairs of words that were really seen.
const SMOOTH: f32 = 40.0;
/// Share of the usual words of business applications among the later words.
const USUAL: f32 = 0.4;
/// How much of the first and of the later words come from the vocabulary of the site.
const SITE_FIRST: f32 = 0.1;
const SITE_LATER: f32 = 0.25;
/// How many names it takes until the style of the site counts as much as the general one.
const STYLE: f32 = 4.0;
/// Weight of the plural or singular of a word of the site.
const PLURAL: f32 = 0.4;
const LONGEST_WORD: usize = 18;
const MOST_WORDS: u8 = 5;
/// Joined, with - or _, and with a space or a dot (short names do not show the last two).
const SEPARATORS: [(&str, f32); 5] = [("", 0.60), ("-", 0.16), ("_", 0.18), (" ", 0.04), (".", 0.02)];
/// How often the same separator is used again.
const SAME: f32 = 0.9;

const YEARS: std::ops::RangeInclusive<u32> = 2008..=2027;
const YEAR_SHARE: f32 = 0.4;

type Counts = HashMap<String, f32>;

pub struct Model {
    /// All words in alphabetical order. The first three are markers.
    words: Vec<String>,
    first: Vec<f32>,
    later: Vec<f32>,
    /// Words by how often they stand later in a name.
    top: Vec<u32>,
    /// Position in `top`, or a large number.
    rank: Vec<usize>,
    follow: Vec<Vec<(u32, f32)>>,
    pairs: HashMap<(u32, u32), f32>,
    total: Vec<f32>,
    /// How likely a name ends after this word.
    end: Vec<f32>,
    numbers: Vec<(String, f32)>,
    /// How often each word was seen, to cut other names into words.
    counts: Counts,
    all: f32,
}

/// The vocabulary of one site. Its words are likely to appear in other names of the same site.
#[derive(Default)]
pub struct Site {
    /// Words the model does not know. Their numbers follow after those of the model.
    extra: Vec<String>,
    share: HashMap<u32, f32>,
    /// The words with the highest share first.
    order: Vec<u32>,
    /// How often each separator is used on this site.
    separators: Option<[f32; SEPARATORS.len()]>,
}

/// A name or word of the site and how much it counts.
pub struct Clue<'a> {
    pub name: &'a str,
    pub weight: f32,
    /// A real name, so its separators show the style of the site.
    pub real: bool,
}

/// A name guessed by the model, without its ending.
pub struct Stem {
    pub text: String,
    /// The words it is made of, for the report.
    pub parts: String,
    /// Logarithm of the probability.
    pub score: f32,
}

struct State {
    score: f32,
    text: String,
    parts: String,
    last: u32,
    sep: Option<usize>,
    words: u8,
    done: bool,
}

impl PartialEq for State {
    fn eq(&self, o: &State) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for State {}
impl PartialOrd for State {
    fn partial_cmp(&self, o: &State) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for State {
    fn cmp(&self, o: &State) -> Ordering {
        self.score.total_cmp(&o.score).then_with(|| o.text.cmp(&self.text))
    }
}

/// File endings that also appear inside names, such as login.aspx.cs. They are no words.
const ENDINGS: [&str; 24] = [
    "aspx", "asp", "ascx", "asmx", "ashx", "asax", "cs", "vb", "svc", "config", "master", "html", "htm", "shtml", "php", "cfm", "jsp",
    "js", "css", "xml", "wsdl", "txt", "cshtml", "designer",
];

/// The name without its ending, or without all of them.
pub fn stem(name: &str) -> &str {
    let mut s = name.rfind('.').filter(|&i| i > 0).map_or(name, |i| &name[..i]);
    while let Some((a, e)) = s.rsplit_once('.').filter(|(a, _)| !a.is_empty()) {
        if !ENDINGS.contains(&e.to_lowercase().as_str()) {
            break;
        }
        s = a;
    }
    s
}

/// Runs of letters and runs of digits.
fn runs(stem: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut kind = 0;
    for c in stem.chars() {
        let now = if c.is_ascii_alphabetic() {
            1
        } else if c.is_ascii_digit() {
            2
        } else {
            0
        };
        if now > 0 {
            if now != kind {
                out.push(String::new());
            }
            out.last_mut().expect("just added").push(c.to_ascii_lowercase());
        }
        kind = now;
    }
    out
}

/// The most likely way to cut a run of letters into words.
fn cut(run: &str, words: &Counts, total: f32) -> Vec<String> {
    let n = run.len();
    let mut best = vec![(f32::NEG_INFINITY, 0); n + 1];
    best[0].0 = 0.0;
    for i in 1..=n {
        for j in i.saturating_sub(LONGEST_WORD)..i {
            let w = &run[j..i];
            let p = match words.get(w) {
                Some(k) if w.len() > 1 => (k / total).ln(),
                _ => -12.0 - 3.2 * w.len() as f32,
            };
            if best[j].0 + p > best[i].0 {
                best[i] = (best[j].0 + p, j);
            }
        }
    }
    let mut out = vec![];
    let mut i = n;
    while i > 0 {
        out.push(run[best[i].1..i].to_string());
        i = best[i].1;
    }
    out.reverse();
    out
}

/// Words with their weight. `# 20` in the list starts a group of less common words.
fn english(list: &str) -> Counts {
    let mut weight = 3.0;
    let mut out = Counts::new();
    for l in list.lines() {
        match l.trim() {
            "# 20" => weight = 1.0,
            "# 35" => weight = 0.3,
            w if w.is_empty() || w.starts_with('#') => {}
            w => {
                out.insert(w.to_string(), weight);
            }
        }
    }
    out
}

impl Model {
    pub fn train<'a>(names: impl Iterator<Item = &'a str>, usual: &[String], english_list: &str) -> Model {
        let english = english(english_list);
        let names: Vec<Vec<String>> = names.map(|n| runs(stem(n))).filter(|r| !r.is_empty()).collect();
        let mut distinct: HashMap<&str, f32> = HashMap::new();
        let mut words = Counts::new();
        for r in &names {
            for w in r.iter().filter(|w| !w.as_bytes()[0].is_ascii_digit()) {
                *distinct.entry(w).or_default() += 1.0;
                // Separators and digits show where words begin and end.
                if r.len() > 1 {
                    *words.entry(w.clone()).or_default() += 1.0;
                }
            }
        }
        let known = |words: Counts, share: f32| {
            let mut words: Counts = words.into_iter().filter(|(w, k)| w.len() > 1 && (*k > 1.0 || english.contains_key(w))).collect();
            for (w, k) in &english {
                *words.entry(w.clone()).or_default() += k * share;
            }
            words
        };
        words = known(words, 1.0);
        let mut cuts: HashMap<&str, Vec<String>> = HashMap::new();
        for round in 0..3 {
            let total = words.values().sum();
            cuts = distinct.keys().map(|r| (*r, cut(r, &words, total))).collect();
            if round < 2 {
                let mut next = Counts::new();
                for (r, parts) in &cuts {
                    for p in parts {
                        *next.entry(p.clone()).or_default() += distinct[r];
                    }
                }
                words = known(next, 0.3);
            }
        }

        let mut all: Vec<String> = cuts.values().flatten().chain(english.keys()).cloned().collect::<HashSet<_>>().into_iter().collect();
        all.sort();
        let mut list = vec!["^".to_string(), "$".to_string(), "#".to_string()];
        list.append(&mut all);
        let index: HashMap<&str, u32> = list.iter().enumerate().map(|(i, w)| (w.as_str(), i as u32)).collect();
        let n = list.len();
        let (mut first, mut later) = (vec![0f32; n], vec![0f32; n]);
        for (w, k) in &english {
            let i = index[w.as_str()] as usize;
            first[i] += k * 0.15;
            later[i] += k * 0.05;
        }
        let mut pairs: HashMap<(u32, u32), f32> = HashMap::new();
        let mut numbers: HashMap<&str, f32> = HashMap::new();
        for r in &names {
            let mut last = START;
            for run in r {
                let ids: Vec<u32> = match cuts.get(run.as_str()) {
                    Some(parts) => parts.iter().map(|p| index[p.as_str()]).collect(),
                    None => {
                        *numbers.entry(run).or_default() += 1.0;
                        vec![NUMBER]
                    }
                };
                for id in ids {
                    *(if last == START { &mut first } else { &mut later }).get_mut(id as usize).expect("known word") += 1.0;
                    *pairs.entry((last, id)).or_default() += 1.0;
                    last = id;
                }
            }
            later[END as usize] += 1.0;
            *pairs.entry((last, END)).or_default() += 1.0;
        }
        let mut follow = vec![vec![]; n];
        let mut total = vec![0f32; n];
        for (&(a, b), &k) in &pairs {
            total[a as usize] += k;
            follow[a as usize].push((b, k));
        }
        for f in &mut follow {
            f.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        }
        for counts in [&mut first, &mut later] {
            let sum: f32 = counts.iter().sum();
            counts.iter_mut().for_each(|k| *k /= sum);
        }
        // Words of business applications are more common on real servers than in public lists.
        let usual: Vec<usize> = usual.iter().filter_map(|w| index.get(w.to_lowercase().as_str())).map(|i| *i as usize).collect();
        later.iter_mut().for_each(|k| *k *= 1.0 - if usual.is_empty() { 0.0 } else { USUAL });
        for i in &usual {
            later[*i] += USUAL / usual.len() as f32;
        }
        let mut top: Vec<u32> = (3..n as u32).filter(|&i| later[i as usize] > 0.0).collect();
        top.sort_by(|a, b| later[*b as usize].total_cmp(&later[*a as usize]).then(a.cmp(b)));
        top.truncate(600);
        let mut rank = vec![usize::MAX; n];
        top.iter().enumerate().for_each(|(i, w)| rank[*w as usize] = i);
        // Public lists are old, so recent years get a fixed share.
        let sum: f32 = numbers.values().sum::<f32>().max(1.0);
        let years: Vec<String> = YEARS.map(|y| y.to_string()).collect();
        for y in &years {
            *numbers.entry(y).or_default() += sum * YEAR_SHARE / years.len() as f32;
        }
        let sum = sum * (1.0 + YEAR_SHARE);
        let mut numbers: Vec<(String, f32)> =
            numbers.into_iter().filter(|(w, _)| w.len() < 5).map(|(w, k)| (w.to_string(), (k / sum).ln())).collect();
        numbers.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        numbers.truncate(70);
        let mut m = Model {
            words: list,
            first,
            later,
            top,
            rank,
            follow,
            pairs,
            total,
            end: vec![],
            numbers,
            all: words.values().sum(),
            counts: words,
        };
        m.end = (0..n as u32).map(|w| m.after(&Site::default(), w, m.seen(w, END), END)).collect();
        m
    }

    /// Cuts a name into its words: `doctorhomepage` gives doctor, home and page.
    pub fn words(&self, name: &str) -> Vec<String> {
        runs(name).iter().filter(|r| !r.as_bytes()[0].is_ascii_digit()).flat_map(|r| cut(r, &self.counts, self.all)).collect()
    }

    pub fn site<'a>(&self, clues: impl Iterator<Item = Clue<'a>>) -> Site {
        let mut site = Site::default();
        let mut new: HashMap<String, u32> = HashMap::new();
        let mut style = SEPARATORS.map(|(_, p)| p * STYLE);
        for Clue { name, weight, real } in clues {
            if real {
                let words = self.words(name).len();
                let marks: Vec<usize> = name.trim_matches(['-', '_', ' ', '.']).chars().filter_map(|c| "-_ .".find(c)).collect();
                marks.iter().for_each(|m| style[m + 1] += 1.0);
                style[0] += words.saturating_sub(1 + marks.len()) as f32;
            }
            for run in runs(name).iter().filter(|r| !r.as_bytes()[0].is_ascii_digit()) {
                for w in cut(run, &self.counts, self.all).into_iter().filter(|w| w.len() > 1) {
                    let known = self.words[3..].binary_search(&w).ok().map(|i| i as u32 + 3);
                    let id = known.unwrap_or_else(|| {
                        *new.entry(w.clone()).or_insert_with(|| {
                            site.extra.push(w);
                            (self.words.len() + site.extra.len() - 1) as u32
                        })
                    });
                    *site.share.entry(id).or_default() += weight;
                    // customer and customers often stand side by side.
                    let text = self.text(&site, id).to_string();
                    let other = text.strip_suffix('s').map_or_else(|| format!("{text}s"), str::to_string);
                    if let Ok(i) = self.words[3..].binary_search(&other) {
                        *site.share.entry(i as u32 + 3).or_default() += weight * PLURAL;
                    }
                }
            }
        }
        let all: f32 = style.iter().sum();
        site.separators = Some(style.map(|k| k / all));
        let sum: f32 = site.share.values().sum();
        site.share.values_mut().for_each(|k| *k /= sum);
        site.order = site.share.keys().copied().collect();
        site.order.sort_by(|a, b| site.share[b].total_cmp(&site.share[a]).then(a.cmp(b)));
        site
    }

    fn after(&self, site: &Site, last: u32, seen: f32, word: u32) -> f32 {
        let i = word as usize;
        let general = if last == START {
            self.first.get(i).copied().unwrap_or(0.0)
        } else {
            let total = self.total.get(last as usize).copied().unwrap_or(0.0);
            (seen + SMOOTH * self.later.get(i).copied().unwrap_or(0.0)) / (total + SMOOTH)
        };
        if site.share.is_empty() || word <= NUMBER {
            return general.ln();
        }
        let mix = if last == START { SITE_FIRST } else { SITE_LATER };
        ((1.0 - mix) * general + mix * site.share.get(&word).copied().unwrap_or(0.0)).ln()
    }

    /// How likely is this name, without its ending?
    pub fn score(&self, name: &str, site: &Site) -> f32 {
        let mut last = START;
        let mut sum = 0.0;
        let mut sep = None;
        let mut rest = name.to_lowercase();
        for w in
            runs(name).iter().flat_map(|r| if r.as_bytes()[0].is_ascii_digit() { vec![r.clone()] } else { cut(r, &self.counts, self.all) })
        {
            let at = rest.find(&w).unwrap_or(0);
            if last != START {
                let now = SEPARATORS.iter().position(|(s, _)| *s == &rest[..at]).unwrap_or(4);
                sum += Self::separator(site, sep, now);
                sep = Some(now);
            }
            rest = rest[at + w.len()..].to_string();
            let id = if w.as_bytes()[0].is_ascii_digit() {
                sum += self.numbers.iter().find(|(n, _)| *n == w).map_or(-7.0, |(_, p)| *p);
                NUMBER
            } else {
                let new = || site.extra.iter().position(|x| *x == w).map(|i| (i + self.words.len()) as u32);
                self.words[3..].binary_search(&w).ok().map(|i| i as u32 + 3).or_else(new).unwrap_or(NUMBER)
            };
            sum += self.after(site, last, self.seen(last, id), id).max(-16.0);
            last = id;
        }
        sum + self.end(last)
    }

    fn text<'a>(&'a self, site: &'a Site, id: u32) -> &'a str {
        let i = id as usize;
        self.words.get(i).unwrap_or_else(|| &site.extra[i - self.words.len()])
    }

    fn end(&self, id: u32) -> f32 {
        // A new word ends a name about as often as not.
        self.end.get(id as usize).copied().unwrap_or(-0.7)
    }

    fn seen(&self, last: u32, word: u32) -> f32 {
        self.pairs.get(&(last, word)).copied().unwrap_or(0.0)
    }

    fn starting_with(&self, letters: &str) -> std::ops::Range<usize> {
        let words = &self.words[3..];
        let a = words.partition_point(|w| w.as_str() < letters);
        let b = a + words[a..].partition_point(|w| w.starts_with(letters));
        a + 3..b + 3
    }

    fn separator(site: &Site, before: Option<usize>, now: usize) -> f32 {
        let p = site.separators.map_or(SEPARATORS[now].1, |s| s[now]);
        match before {
            Some(b) if b == now => SAME.ln(),
            Some(_) => (p * (1.0 - SAME)).ln(),
            None => p.ln(),
        }
    }

    /// The most likely names whose short name starts with `base`, best first.
    pub fn guess(&self, base: &str, max: usize, site: &Site) -> Vec<Stem> {
        // `limits` knows how good a name must be to still count.
        let mut limits = Limits { best: BinaryHeap::new(), enough: 2 * max };
        let mut heap = BinaryHeap::new();
        // First explain the visible letters with whole words and the start of a word. `done` means: all letters used.
        let mut open = BinaryHeap::from([State {
            score: 0.0,
            text: String::new(),
            parts: String::new(),
            last: START,
            sep: None,
            words: 0,
            done: false,
        }]);
        let base = base.to_lowercase();
        while let Some(s) = open.pop() {
            let used = s.text.chars().filter(|c| *c != ' ').count();
            let rest = &base[used..];
            if rest.is_empty() {
                heap.push(s);
                continue;
            }
            let next = |word: &str, id: u32, score: f32, sep: Option<usize>, tail: &str| State {
                score,
                text: format!("{}{word}{tail}", s.text),
                parts: if s.parts.is_empty() { word.to_string() } else { format!("{} + {word}", s.parts) },
                last: id,
                sep: sep.or(s.sep),
                words: s.words + 1,
                done: false,
            };
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            if digits > 0 {
                let p = self.after(site, s.last, self.seen(s.last, NUMBER), NUMBER).max(-12.0) - 3.0;
                open.push(next(&rest[..digits], NUMBER, s.score + p, None, ""));
                continue;
            }
            let extra = (0..site.extra.len()).filter(|i| site.extra[*i].starts_with(rest)).map(|i| i + self.words.len());
            for id in self.starting_with(rest).chain(extra) {
                let id = id as u32;
                let score = s.score + self.after(site, s.last, self.seen(s.last, id), id);
                if limits.allow(score, score + self.end(id)) {
                    heap.push(next(self.text(site, id), id, score, None, ""));
                }
            }
            for n in 1..rest.len() {
                let (word, left) = rest.split_at(n);
                if !word.bytes().all(|b| b.is_ascii_alphabetic()) {
                    break;
                }
                let new = || site.extra.iter().position(|w| w == word).map(|i| (i + self.words.len()) as u32);
                let found =
                    self.words[3..].binary_search_by(|w| w.as_str().cmp(word)).ok().map(|i| i as u32 + 3).or_else(new).filter(|_| n > 1);
                // Unknown letters, such as a company name, are possible but unlikely.
                let unknown = -9.0 - 3.0 * n as f32;
                let p = found.map_or(unknown, |id| self.after(site, s.last, self.seen(s.last, id), id)).max(unknown);
                let id = found.unwrap_or(NUMBER);
                // A space would not be visible here, so it is always possible.
                let after: &[(usize, &str)] = match left.as_bytes()[0] {
                    b'-' => &[(1, "-")],
                    b'_' => &[(2, "_")],
                    _ => &[(0, ""), (3, " ")],
                };
                for (sep, tail) in after {
                    let score = s.score + p + Self::separator(site, s.sep, *sep);
                    if limits.open(score) {
                        open.push(next(word, id, score, Some(*sep), tail));
                    }
                }
            }
        }

        // Then always continue the best one.
        let mut out = vec![];
        let mut names = HashSet::new();
        while let Some(s) = heap.pop() {
            if s.done {
                if names.insert(s.text.clone()) {
                    out.push(Stem { text: s.text, parts: s.parts, score: s.score });
                    if out.len() >= max {
                        break;
                    }
                }
                continue;
            }
            heap.push(State { score: s.score + self.end(s.last), text: s.text.clone(), parts: s.parts.clone(), done: true, ..s });
            if s.words >= MOST_WORDS || s.text.ends_with(['-', '_', ' ']) {
                continue;
            }
            let more = |text: &str, id: u32, score: f32, sep: usize| State {
                score,
                text: format!("{}{}{text}", s.text, SEPARATORS[sep].0),
                parts: format!("{} + {text}", s.parts),
                last: id,
                sep: Some(sep),
                words: s.words + 1,
                done: false,
            };
            if s.last != NUMBER {
                let p = self.after(site, s.last, self.seen(s.last, NUMBER), NUMBER);
                for (n, share) in &self.numbers {
                    for sep in 0..SEPARATORS.len() {
                        let score = s.score + p + share + Self::separator(site, s.sep, sep);
                        if limits.allow(score, score + self.end(NUMBER)) {
                            heap.push(more(n, NUMBER, score, sep));
                        }
                    }
                }
            }
            let mut add = |w: u32, k: f32| {
                let p = self.after(site, s.last, k, w);
                let mut any = false;
                for sep in 0..SEPARATORS.len() {
                    let score = s.score + p + Self::separator(site, s.sep, sep);
                    if limits.allow(score, score + self.end(w)) {
                        heap.push(more(self.text(site, w), w, score, sep));
                        any = true;
                    }
                }
                any
            };
            let mut already = vec![false; self.top.len()];
            let follow = self.follow.get(s.last as usize).map_or(&[][..], Vec::as_slice);
            let of_site = site.order.iter().map(|w| (*w, self.seen(s.last, *w)));
            for (w, k) in of_site.chain(follow.iter().copied().filter(|(w, _)| *w > NUMBER && !site.share.contains_key(w))) {
                add(w, k);
                if let Some(a) = self.rank.get(w as usize).and_then(|r| already.get_mut(*r)) {
                    *a = true;
                }
            }
            for (i, w) in self.top.iter().enumerate() {
                // They come in falling order, so after the first one that is too unlikely the rest is as well.
                if !already[i] && !add(*w, 0.0) {
                    break;
                }
            }
        }
        out
    }
}

/// The scores of the best names so far, the worst one on top. It keeps the search small.
struct Limits {
    best: BinaryHeap<std::cmp::Reverse<Score>>,
    enough: usize,
}

impl Limits {
    fn open(&self, part: f32) -> bool {
        self.best.len() < self.enough || self.best.peek().is_none_or(|l| part > l.0 .0)
    }

    /// Is a part with this score still worth a look? `whole` is its score as a finished name.
    fn allow(&mut self, part: f32, whole: f32) -> bool {
        if !self.open(part) {
            return false;
        }
        if self.best.len() >= self.enough {
            let worst = self.best.peek().map_or(f32::NEG_INFINITY, |l| l.0 .0);
            if whole > worst {
                self.best.pop();
                self.best.push(std::cmp::Reverse(Score(whole)));
            }
        } else {
            self.best.push(std::cmp::Reverse(Score(whole)));
        }
        true
    }
}

#[derive(PartialEq)]
struct Score(f32);
impl Eq for Score {}
impl PartialOrd for Score {
    fn partial_cmp(&self, o: &Score) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Score {
    fn cmp(&self, o: &Score) -> Ordering {
        self.0.total_cmp(&o.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small() -> Model {
        let names = [
            "customer_list.aspx",
            "customerlist.aspx",
            "customer-reports",
            "report2019.pdf",
            "report_list.aspx",
            "order-reports",
            "orderlist.aspx",
        ];
        Model::train(names.into_iter(), &[], "customer\nreports\nreport\norder\nlist\ninvoice\n")
    }

    #[test]
    fn joins_words_it_never_saw_together() {
        let g = small().guess("INVOIC", 50, &Site::default());
        assert_eq!(g[0].text, "invoice");
        let r = g.iter().find(|s| s.text == "invoicelist").expect("invoice + list");
        assert_eq!(r.parts, "invoice + list");
        assert!(g.windows(2).all(|w| w[0].score >= w[1].score));
    }

    #[test]
    fn explains_all_visible_letters() {
        let m = small();
        assert!(m.guess("ORDERR", 20, &Site::default()).iter().any(|s| s.text == "orderreports"));
        for base in ["ORDER_", "A1B2C3", "X-YZ", "AB CD"] {
            let want = base.to_lowercase();
            assert!(
                m.guess(base, 30, &Site::default()).iter().all(|s| s.text.replace([' ', '.'], "").starts_with(&want.replace(' ', ""))),
                "{base}"
            );
        }
    }

    #[test]
    fn words_of_the_site_come_first() {
        let m = small();
        let place = |site: &Site| m.guess("ORDERK", 200, site).iter().position(|s| s.text == "orderkrvolist");
        let site = m.site([Clue { name: "krvoreports", weight: 5.0, real: true }].into_iter());
        assert!(place(&site).expect("a name of the site") < 5);
        assert_eq!(place(&Site::default()), None);
        assert_eq!(m.words("krvo-orderlist2"), ["krvo", "order", "list"]);
    }
}
