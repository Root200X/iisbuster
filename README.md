# iisbuster

Finds IIS short file names (the `~1` names) and works out the full names.

**Only test sites you are allowed to test.** Runs on Windows and Linux.

Windows keeps a second, short name for long file names: `wsalpinecustomerreports` is also `WSALPI~1`. Many IIS servers answer differently when a short name exists. iisbuster reads these names letter by letter and then guesses the rest, using common names and words from the site itself.

## Install

You need Rust 1.87 or newer. Get it from <https://rustup.rs>.

**Windows:** when the Rust installer asks for the Visual Studio C++ Build Tools, accept them. Then, in PowerShell or cmd:

```
cargo install --locked --git https://github.com/Root200X/iisbuster
```

**Linux** (Debian or Ubuntu package names):

```bash
sudo apt install build-essential pkg-config libssl-dev
cargo install --locked --git https://github.com/Root200X/iisbuster
```

Check it:

```
iisbuster --version
```

If the command is not found, open a new terminal. The program is in `.cargo/bin` in your home folder (Windows: `%USERPROFILE%\.cargo\bin`), and that folder must be in your PATH. The word lists are inside the program, so nothing else is needed.

To update, run the install command again. To remove it: `cargo uninstall iisbuster`

## Start

```bash
iisbuster https://target/app/ --check                    # vulnerable or not?
iisbuster https://target/app/                            # find and guess
iisbuster https://target/app/ --learn ./leaked_files     # also use words from files you have
iisbuster https://target/app/ --start WS --depth 0       # only names that begin with WS
iisbuster https://target/app/ --proxy http://127.0.0.1:8080 -k    # through Burp
```

Example output:

```
[+] VULNERABLE  OPTIONS .../a.aspx  name exists = 404, made-up name = 200
[+] WSALPI~1
[+] WSALPI~1         -> wsalpinecustomerreports   CONFIRMED (301, made-up name 404)
      joined words: "ws" (prefix list) + "AlpineCustomerReports" (Web.config:2)
[?] QX7ZKK~1         1 name(s) not resolved after 12 guesses
```

## How it guesses

| Order | Source | Example |
|---|---|---|
| Known words | `names.txt` and `common.txt` (105,000 names from real projects and sites) | `CUSTOM~1` = `customerreports` |
| Target words | pages, found names, `--learn` files | `Web.config` = `AlpineCustomerReports` |
| Joined words | two words, or unknown letters and a word (`joins_pages.txt`, `joins_folders.txt`, `prefixes.txt`) | `krvo` + `reports` |
| Numbers | the same name with other numbers or years | `Report 5.txt` = `Report 2.txt` |
| Variations | `endings.txt` | `reports_old` |
| File endings | `extensions.txt` | `.ASP` = `.aspx` or `.asp` |
| AI, off by default | a program you choose with `--ai` | `--ai "ollama run llama3.2"` |

- Every guess must follow the exact Windows rule for short names, including the hash form (`CUB87E~1`). Others are dropped without a request.
- `CONFIRMED` means: the name got a different answer than made-up names, twice, and the same word with extra letters did not.
- Hash names are solved on your computer: only names with the right hash are sent.
- IIS answers 404 for some file types even when they exist (`.config`, `.bak`, `.cs`, `.mdb`). For these the tool tries only 20 guesses and shows them as possible names. A name the server rejected is never shown.
- A short name shows only the first 6 letters. Some full names stay unknown.
- To use your own lists, copy the `words` folder from this repository, change the files and give it with `--words DIR`.

### What to expect

Measured on 687 names from real projects and sites, with no clue from the site (`cargo run --release --example benchmark`):

| | first guess | first 20 | first 100 | first 300 |
|---|---|---|---|---|
| name is in the lists | 53% | 93% | 99% | 100% |
| name is not in the lists | 6% | 21% | 26% | 30% |

Words from the site can help a lot with the second line, so use `--learn` and `--wordlist` when you can. `--guesses 100` is much faster and loses little.

## Which servers

Any IIS site with 8.3 names on its drive, with or without ASP.NET. Tested on IIS 10 (Windows Server 2016) with plain folders, ASP.NET 2.0 and 4, http and https. Older IIS versions should work through the GET check, but were not tested. A server can be safe because short names are turned off; then the tool says so.

If the check finds nothing, try `--method TRACE` or `--method DEBUG`. It scans one site at a time.

## Safety

- Sends only OPTIONS, GET and HEAD, unless you choose TRACE or DEBUG. 2 requests per second, 5000 at most, unless you change it.
- Stops at the first 429, 502, 503 or 504, after three failed tries, or when the server starts to answer differently. If only one application behind a found name is down, it is noted and left alone.
- Stays on the given host and below the given folder. Does not follow redirects and does not download the files it finds.
- HEAD on an existing `.aspx` page can still run that page. Use `--no-confirm` to only list likely names.
- Values that look like passwords, keys or user names in `--learn` files are not used. Unusual formats can slip through, so look at the files first.
- `--ai` shows the full text and asks before it is passed on. It can contain names from your client's site.

## Results

Each scan gets its own folder in `iisbuster-results`:

- `report.md`: names, how each was found, and `curl` commands to repeat it by hand
- `result.json`: the same for other tools
- `requests.jsonl`: every request with time and answer

Continue a stopped scan with the same options and `--resume FOLDER`. Exit codes: 0 finished, 2 stopped early, 1 wrong input.

## Build from the source

```bash
git clone https://github.com/Root200X/iisbuster
cd iisbuster
cargo test
sh build.sh      # puts the program in dist (on Windows run it in Git Bash)
```

## Licence

Copyright 2026 ROOT200X. Apache License 2.0, see `LICENSE`.

The general name lists come from Shortscan by Bitquark (MIT licence), see `words/THIRD-PARTY.txt`.

Crafted by ROOT200X
