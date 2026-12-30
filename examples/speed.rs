//! How long does the guesser think? cargo run --release --example speed
use iisbuster::{
    guess::{make, Known, Lists},
    learn::Words,
    model::Site,
    shortname::plain_short,
};
use std::time::Instant;
fn main() {
    let lists = Lists::load(None, &[]).unwrap();
    let t = Instant::now();
    lists.model();
    println!("counting the word model: {:?}", t.elapsed());
    let mut words = Words::new();
    for n in ["doctorhomepage.aspx", "adminlogin.aspx", "patientlist.aspx", "orderdetails.aspx"] {
        words.add(n, "found");
    }
    let t = Instant::now();
    let known = Known::new(&words, &lists, &["PATIEN", "ORDERD", "ADMINL", "CUSTOM"]);
    println!("words of the site: {:?}", t.elapsed());
    for n in ["customerlist.aspx", "adminorders.aspx", "defaultpage.aspx", "viewdetails.aspx", "customerfiles"] {
        let (base, ext) = plain_short(n).unwrap();
        let t = Instant::now();
        make(&base, &ext, &known, &lists, 500);
        let all = t.elapsed();
        let t = Instant::now();
        lists.model().guess(&base, 500, &Site::default());
        println!("{base}: {all:?}, word model alone {:?}", t.elapsed());
    }
    for title in ["hash CUB87E", "the same again"] {
        let t = Instant::now();
        make("CUB87E", "TXT", &known, &lists, 500);
        println!("{title}: {:?}", t.elapsed());
    }
}
