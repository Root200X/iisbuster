//! Windows 8.3 short-name rules (checked against real NTFS names, see tests).

/// The parts of a long name that decide its short name.
#[derive(Debug, Clone, PartialEq)]
pub struct ShortForm {
    /// Cleaned upper-case base, not cut yet.
    pub base: String,
    /// Upper-case extension, at most 3 characters.
    pub ext: String,
    /// False when Windows keeps the name as it is and creates no `~1` name.
    pub has_tilde: bool,
}

fn clean(s: &str) -> (String, bool) {
    let mut changed = false;
    let mut out = String::new();
    for c in s.chars() {
        match c {
            ' ' | '.' => changed = true,
            '+' | ',' | ';' | '=' | '[' | ']' => {
                out.push('_');
                changed = true;
            }
            c => out.extend(c.to_uppercase()),
        }
    }
    (out, changed)
}

pub fn short_form(long: &str) -> ShortForm {
    let trimmed = long.trim_start_matches('.');
    let (base, ext) = match trimmed.rfind('.') {
        Some(i) => (&trimmed[..i], &trimmed[i + 1..]),
        None => (trimmed, ""),
    };
    let (b, changed_b) = clean(base);
    let (e, changed_e) = clean(ext);
    let has_tilde = changed_b || changed_e || trimmed.len() != long.len() || b.chars().count() > 8 || e.chars().count() > 3;
    ShortForm { base: b, ext: e.chars().take(3).collect(), has_tilde }
}

/// The 4 hex digits Windows uses once four similar names exist.
/// It depends on upper and lower case.
pub fn checksum(long: &str) -> String {
    digits(roll(0, long))
}

/// Goes on with a checksum: `roll(roll(0, "ab"), "cd")` is `roll(0, "abcd")`.
pub fn roll(state: u16, text: &str) -> u16 {
    text.encode_utf16().fold(state, |c, u| c.wrapping_mul(0x25).wrapping_add(u))
}

/// The 4 visible digits for the state after the last letter.
pub fn digits(state: u16) -> String {
    let t = (state as i32).wrapping_mul(314_159_269).unsigned_abs() as u64;
    let t = t - ((t * 1_152_921_497) >> 60) * 1_000_000_007;
    let c = t as u16;
    let c = (c & 0xf000) >> 12 | (c & 0x0f00) >> 4 | (c & 0x00f0) << 4 | (c & 0x000f) << 12;
    format!("{c:04X}")
}

/// Visible letters and ending of the normal (not hashed) short name, if Windows makes one.
pub fn plain_short(long: &str) -> Option<(String, String)> {
    let f = short_form(long);
    (f.has_tilde && f.base.chars().count() > 2).then(|| (f.base.chars().take(6).collect(), f.ext))
}

/// Could Windows have given `long` the short name `base~N.ext`?
pub fn fits(long: &str, base: &str, ext: &str) -> bool {
    let f = short_form(long);
    if !f.has_tilde || f.ext != ext {
        return false;
    }
    let plain: String = f.base.chars().take(6).collect();
    if f.base.chars().count() > 2 && plain == base {
        return true;
    }
    fits_hash(&f, long, base)
}

fn fits_hash(f: &ShortForm, long: &str, base: &str) -> bool {
    let start: String = f.base.chars().take(2).collect();
    match base.strip_prefix(start.as_str()) {
        Some(rest) if rest.len() == 4 => rest == checksum(long),
        _ => false,
    }
}

/// True for names such as CUB87E that may hold a hash instead of letters.
pub fn may_be_hash(base: &str) -> bool {
    let n = base.chars().count();
    (5..=6).contains(&n) && base.chars().skip(n - 4).all(|c| c.is_ascii_digit() || ('A'..='F').contains(&c))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every pair here was created by Windows 11 itself (`dir /x`).
    #[test]
    fn matches_real_windows_names() {
        for (long, base, ext) in [
            ("wsalpinecustomerreports", "WSALPI", ""),
            (".gitignore", "GITIGN", ""),
            ("a+b.html", "A_B", "HTM"),
            ("Customer Report 1.txt", "CUSTOM", "TXT"),
            ("Customer Report 5.txt", "CUB87E", "TXT"),
            ("Customer Report 6.txt", "CUACB5", "TXT"),
            ("index.html", "INDEX", "HTM"),
            ("my report v2.aspx", "MYREPO", "ASP"),
            ("reports_old", "REPORT", ""),
            ("Web.config.bak", "WEBCON", "BAK"),
            ("a.html", "A5FAB", "HTM"),
            ("ab.html", "AB74F4", "HTM"),
            ("a b", "AB2761", ""),
            ("x.config", "X6D56", "CON"),
            ("ab.json.txt", "ABJSON", "TXT"),
            ("abc.html", "ABC", "HTM"),
            ("backup.tar.gz", "BACKUP", "GZ"),
            ("file,name;x.txt", "FILE_N", "TXT"),
            ("a&b's copy.txt", "A&B'SC", "TXT"),
            ("trail 1.x y", "TRAIL1", "XY"),
            ("my_long-name(1).aspx", "MY_LON", "ASP"),
        ] {
            assert!(fits(long, base, ext), "{long} should fit {base}.{ext}");
        }
    }

    #[test]
    fn names_that_need_no_short_name_never_fit() {
        assert!(!fits("horizon", "HORIZO", ""));
        assert!(!fits("reports", "REPORT", ""));
        assert!(!fits("web.asp", "WEB", "ASP"));
    }

    #[test]
    fn wrong_names_do_not_fit() {
        assert!(!fits("wsalpinecustomerreports", "WSALPI", "ZIP"));
        assert!(!fits("alpinecustomerreports", "WSALPI", ""));
        assert!(!fits("Customer Report 6.txt", "CUB87E", "TXT"));
        assert!(!fits("customer report 5.txt", "CUB87E", "TXT")); // case matters in the hash
    }

    #[test]
    fn hash_shape() {
        assert!(may_be_hash("CUB87E") && may_be_hash("A5FAB"));
        assert!(!may_be_hash("CUSTOM") && !may_be_hash("ABC"));
    }
}
