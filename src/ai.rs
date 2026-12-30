//! Optional: asks a program chosen by the user (a local model or a command-line assistant) for more names.
use crate::enumerate::Short;
use crate::learn::Words;
use std::io::{BufRead, Write};
use std::process::{Command, Stdio};

pub fn prompt(open: &[&Short], known: &[String], words: &Words) -> String {
    let mut w: Vec<_> = words.all().iter().filter(|w| !w.part).collect();
    w.sort_by_key(|w| std::cmp::Reverse(w.times));
    let words: Vec<&str> = w.iter().take(150).map(|w| w.text.as_str()).collect();
    format!(
        "During an authorised security test of an IIS web server we read these Windows 8.3 short names:\n{}\n\n\
         Full names already known in the same place: {}\nWords seen on this site: {}\n\n\
         Suggest the most likely full file or folder names for every short name, up to 40 each.\n\
         Rules: the full name starts with the letters before the ~ (spaces and extra dots are left out there). \
         It is longer than 8 letters, or it has a space, a second dot or a longer ending. \
         The 3 letters after the dot are the start of the real ending, so .ASP can be .aspx and .CON can be .config. \
         Without a dot it is usually a folder. \
         Think of joined words, abbreviations, business terms and the language of the words seen on the site.\n\
         Answer with one name per line and nothing else.",
        open.iter().map(|s| s.text()).collect::<Vec<_>>().join("\n"),
        known.join(", "),
        words.join(", ")
    )
}

/// Shows exactly what will be passed on and asks first, unless `yes` is set.
pub fn ask(command: &str, prompt: &str, yes: bool) -> Result<Vec<String>, String> {
    eprintln!("\n--- This text will be passed to: {command}\n{prompt}\n---");
    if !yes {
        eprint!("Send it? [y/N] ");
        let mut a = String::new();
        std::io::stdin().lock().read_line(&mut a).map_err(|e| e.to_string())?;
        if !a.trim().eq_ignore_ascii_case("y") {
            return Ok(vec![]);
        }
    }
    let mut c = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.arg("/C");
        c
    } else {
        let mut c = Command::new("sh");
        c.arg("-c");
        c
    };
    let mut child = c.arg(command).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    let input = child.stdin.take();
    let out = std::thread::scope(|s| {
        // A program may answer without reading everything. Then the pipe closes early, which is no error.
        s.spawn(move || input.map(|mut i| i.write_all(prompt.as_bytes())));
        child.wait_with_output()
    })
    .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!("the command ended with {}", out.status));
    }
    Ok(names(&String::from_utf8_lossy(&out.stdout)))
}

fn names(answer: &str) -> Vec<String> {
    answer
        .lines()
        .map(|l| l.trim().trim_start_matches(['-', '*', '•', ' ']).trim_matches(['`', '"', '/', ' ']).to_string())
        .filter(|l| (2..=80).contains(&l.len()) && l.is_ascii() && !l.contains(['/', '\\', ':', '?', '<', '>', '|', '*']))
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn cleans_the_answer() {
        assert_eq!(super::names("- `ordersarchive`\n\n../etc\nmy file.txt\n"), ["ordersarchive", "my file.txt"]);
    }
    /// The text is larger than any pipe buffer, so writing it always ends in a closed pipe.
    #[test]
    fn a_program_may_answer_without_reading_the_text() {
        assert_eq!(super::ask("echo ordersarchive", &"x".repeat(4 << 20), true), Ok(vec!["ordersarchive".to_string()]));
    }
}
