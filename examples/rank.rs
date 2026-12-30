//! Which guess would find these names? The second list are names of the site that are already known.
//! cargo run --release --example rank customerreports_old.aspx "Sales Report.xlsx" [--known adminhomepage.aspx login.aspx] [--show]
use iisbuster::{
    guess::{make, Known, Lists},
    learn::Words,
    shortname::plain_short,
};
fn main() {
    let args: Vec<String> = std::env::args().skip(1).filter(|a| a != "--show").collect();
    let show = std::env::args().any(|a| a == "--show");
    let mut parts = args.split(|a| a == "--known");
    let (names, found) = (parts.next().unwrap_or(&[]), parts.next().unwrap_or(&[]));
    let lists = Lists::load(None, &[]).unwrap();
    let mut words = Words::new();
    found.iter().for_each(|n| words.add(n, "found"));
    let shorts: Vec<_> = names.iter().chain(found).filter_map(|n| plain_short(n)).collect();
    let known = Known::new(&words, &lists, &shorts.iter().map(|s| s.0.as_str()).collect::<Vec<_>>());
    for n in names {
        let Some((base, ext)) = plain_short(n) else {
            println!("{n}: has no ~1 name");
            continue;
        };
        let t = std::time::Instant::now();
        let g = make(&base, &ext, &known, &lists, 3000);
        if show {
            println!("    {:?}", t.elapsed());
        }
        match g.iter().position(|g| g.name.eq_ignore_ascii_case(n)) {
            Some(i) => println!("{n}: guess {} ({}: {})", i + 1, g[i].level, g[i].why),
            None => println!("{n}: not among {} guesses", g.len()),
        }
        if show {
            println!("    {}", g.iter().take(60).map(|g| format!("{} [{}]", g.name, &g.level[..2])).collect::<Vec<_>>().join(", "));
        }
    }
}
