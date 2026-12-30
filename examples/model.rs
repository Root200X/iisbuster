//! How often is a name the model has never seen among its guesses? cargo run --release --example model [LETTERS...]
use iisbuster::{guess::Lists, model::Site, shortname::plain_short};
use std::collections::HashSet;
fn main() {
    let mut l = Lists::load(None, &[]).unwrap();
    let test: Vec<String> = l
        .common_names()
        .filter(|n| plain_short(n).is_some())
        .enumerate()
        .filter(|(i, _)| i % 150 == 0)
        .map(|(_, n)| n.to_string())
        .collect();
    l.forget(&test.iter().cloned().collect::<HashSet<_>>());
    let t = std::time::Instant::now();
    let m = l.model();
    println!("trained in {:?}", t.elapsed());
    let t = std::time::Instant::now();
    for b in std::env::args().skip(1) {
        println!("{b}: {}", m.guess(&b, 25, &Site::default()).iter().map(|s| s.text.clone()).collect::<Vec<_>>().join(", "));
    }
    let ranks: Vec<Option<usize>> = std::thread::scope(|s| {
        let jobs: Vec<_> = test
            .chunks(test.len() / 8 + 1)
            .map(|part| {
                s.spawn(move || {
                    part.iter()
                        .map(|n| {
                            let (base, _) = plain_short(n).unwrap();
                            let stem = n.rfind('.').filter(|i| *i > 0).map_or(n.as_str(), |i| &n[..i]);
                            m.guess(&base, 1000, &Site::default()).iter().position(|g| g.text.eq_ignore_ascii_case(stem))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        jobs.into_iter().flat_map(|j| j.join().unwrap()).collect()
    });
    for n in [1, 20, 100, 300, 1000] {
        print!("{n}: {:.0}%  ", 100.0 * ranks.iter().filter(|r| r.is_some_and(|r| r < n)).count() as f64 / ranks.len() as f64);
    }
    println!(" {} names, {:?}", ranks.len(), t.elapsed());
}
