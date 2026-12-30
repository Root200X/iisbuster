//! How often is the full name among the first guesses? Without any clue from a site.
//! cargo run --release --example benchmark
use iisbuster::{
    guess::{make, Known, Lists},
    learn::Words,
    shortname::plain_short,
};
use std::collections::HashSet;

fn main() {
    let lists = Lists::load(None, &[]).unwrap();
    let test: Vec<String> = lists
        .common_names()
        .filter(|n| plain_short(n).is_some())
        .enumerate()
        .filter(|(i, _)| i % 150 == 0)
        .map(|(_, n)| n.to_string())
        .collect();
    let mut unknown = Lists::load(None, &[]).unwrap();
    unknown.forget(&test.iter().cloned().collect::<HashSet<_>>());
    for (title, l) in [("names that are in the lists", &lists), ("names taken out of the lists", &unknown)] {
        let threads = 8;
        l.model();
        let ranks: Vec<Option<usize>> = std::thread::scope(|s| {
            let jobs: Vec<_> = test
                .chunks(test.len() / threads + 1)
                .map(|part| {
                    s.spawn(move || {
                        part.iter()
                            .map(|n| {
                                let (base, ext) = plain_short(n).unwrap();
                                make(&base, &ext, &Known::new(&Words::new(), l, &[]), l, 500)
                                    .iter()
                                    .position(|g| g.name.eq_ignore_ascii_case(n))
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            jobs.into_iter().flat_map(|j| j.join().unwrap()).collect()
        });
        let within = |n: usize| 100.0 * ranks.iter().filter(|r| r.is_some_and(|r| r < n)).count() as f64 / ranks.len() as f64;
        println!(
            "{} {title}: first guess {:.0}%, first 20 {:.0}%, first 100 {:.0}%, all 500 {:.0}%",
            test.len(),
            within(1),
            within(20),
            within(100),
            within(500)
        );
    }
}
