# Contributing

Help is welcome, also without writing Rust. New names, results from other IIS versions and clear bug reports all make the tool better.

## Before you post anything

- Never include real targets: no host names, folder names of clients, cookies or passwords. Use invented names.
- Test only on your own server or with permission.

## Easy ways to help

**Add names.** Every list in `words/` is a plain text file with one name per line.

| File | What it holds |
|---|---|
| `common.txt` | names from public projects and sites. The word model learns from it at start-up |
| `names.txt` | usual names and words of business applications |
| `plain.txt` | useful names that have no `~1` name, such as `bin`. The first 30 are also tried in subfolders |
| `endings.txt`, `prefixes.txt` | additions such as `_old`, most likely first |
| `extensions.txt` | which real endings a short ending stands for, such as `ASP`: `aspx`, `asp` |

Only add names from public sources that you may share, and say where they come from.

**Report how another IIS answers.** Tested so far: IIS 10 on Windows Server 2016. For any other version, the status codes for an existing and a made-up name are enough. There is an issue form for it.

## Change the code

```bash
git clone https://github.com/Root200X/iisbuster
cd iisbuster
cargo test --release
```

One file for each step of a scan:

| File | Job |
|---|---|
| `src/oracle.rs` | finds a request form that gives names away, then asks with it |
| `src/enumerate.rs` | reads the short names letter by letter |
| `src/guess.rs` | makes full names that fit and puts them in order |
| `src/model.rs` | the word model: which words follow each other |
| `src/confirm.rs` | proves a name, or rejects it |
| `src/scan.rs` | runs these steps for every folder |
| `src/shortname.rs` | the Windows rules for short names |
| `src/learn.rs` | collects words from pages, files and found names |
| `src/http.rs` | speed limit, request log, stops when the server is down |

### Test a change

1. `cargo test --release` runs whole scans against a small fake IIS (`tests/fake_iis`). It needs no Windows.
2. For guessing, measure before and after:
   ```bash
   cargo run --release --example benchmark                         # names the tool has never seen
   cargo run --release --example sites -- tests/sites/*.txt        # whole scans
   cargo run --release --example rank "Sales Report.xlsx" --show   # why is this name guessed so late?
   ```
   A change of one or two names is chance. Do not tune the tool to the example sites.
3. For new request forms, use a real IIS. `lab/setup-lab.ps1` builds a test server inside a throw-away Windows Server VM.

### Rules that must stay

- A name is `CONFIRMED` only when made-up names get another answer.
- No request changes anything on the server: no PUT, PATCH or DELETE.
- The scan stays in the given folder, keeps the speed limit and stops when the server is down.
- Passwords and keys from `--learn` files are never sent.

### Send it

Run these first. The same checks run for every pull request on Windows and Linux.

```bash
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test --release
```

Keep one pull request to one topic. Your contribution is published under the Apache License 2.0, like the rest of the project.
