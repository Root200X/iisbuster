# iisbuster

Finds IIS short file names (the `~1` names) and works out the full names.

**Only test sites you are allowed to test.** Runs on Windows and Linux.

Windows keeps a second, short name for long file names: `wsalpinecustomerreports` is also `WSALPI~1`. Many IIS servers answer differently when a short name exists. iisbuster reads these names letter by letter, guesses the rest, and proves each full name with the server's own answer.

- Finds hidden files too, such as `web.config.bak`, and looks inside `bin` and `App_Data`.
- Proves names without opening the files, if the server supports the exact check (IIS 10 did in our tests).
- Can prove full names even when short names are turned off.

## Install

### Download

Ready-made programs are on the [release page](https://github.com/Root200X/iisbuster/releases/latest). Nothing else needs to be installed.

**Windows:** download `iisbuster.exe` and start it in PowerShell or cmd. The program is not signed, so Windows may show a warning.

```
.\iisbuster.exe --version
```

**Linux** (64-bit Intel or AMD, Ubuntu 22.04 or newer or a similar system with OpenSSL 3):

```bash
curl -LO https://github.com/Root200X/iisbuster/releases/latest/download/iisbuster-linux
chmod +x iisbuster-linux
./iisbuster-linux --version
```

### Or build it with Rust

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
[+] VULNERABLE  OPTIONS .../~1.rem  name exists = 404, made-up name = 200
[+] WSALPI~1
[+] WEBCON~1.BAK
[+] Full names can be checked without opening the files: OPTIONS NAME::$DATA/~1.rem
[+] bin/   CONFIRMED (404, made-up name 200)
[+] WSALPI~1         -> wsalpinecustomerreports   CONFIRMED (404, made-up name 200)
      joined words: "ws" (prefix list) + "AlpineCustomerReports" (Web.config:2)
[+] WEBCON~1.BAK     -> web.config.bak   CONFIRMED (404, made-up name 200)
[?] QX7ZKK~1         1 name(s) not resolved after 18 guesses
```

## Compared with other tools

Five sites on our own IIS 10 test server, with the file names of five public ASP.NET projects. iisbuster was not tuned with these names. Every tool used its own word list and 20 requests at the same time. December 2026.

| | short names | full names | false names | requests | time per site |
|---|---|---|---|---|---|
| iisbuster 0.2.0 | 106 of 106 | **64 of 106** | 0 | 26,717 | 16 to 68 s |
| Shortscan 0.9.2 (best of 3 runs) | 106 of 106 | 24 of 106 | 0 | 12,480 | 1 to 3 s |
| IIS-ShortName-Scanner 2023.4 | 106 of 106 | none, it does not guess them | 0 | 12,163 | 2 to 4 s |

So: for short names alone, the other tools are faster. For full names, iisbuster finds more but needs about twice as many requests. iisbuster ran with `--rate 200` here. With the normal limit of 5 requests per second such a scan takes 10 to 40 minutes. Five sites are a small test, so your results will differ.

## How it guesses

| Source | Example |
|---|---|
| Known names: 105,000 from public projects and sites | `CUSTOM~1` = `customerreports` |
| Word model: learned from these names which words follow each other | `STAFFD~1.ASP` = `staff` + `details` |
| Words of the site: pages, found names, visible letters, `--learn` files | `doctorhomepage` found, so also `patienthomepage` |
| Numbers and additions | `Report 5.txt` = `Report 2.txt`, `reports_old` |
| Names without a `~1` name, from `plain.txt` | `bin`, `users.txt` |
| AI, off by default: a program you choose with `--ai` | `--ai "ollama run llama3.2"` |

- Every guess must follow the exact Windows rule for short names, including the hash form (`CUB87E~1`). Others are dropped without a request.
- `CONFIRMED` means: the name got a different answer than made-up names, twice, and the same word with extra letters did not.
- If a server does not support the exact check, HEAD requests are compared instead. Then hidden file types cannot be proven and are only shown as possible names.
- A short name shows only the first 6 letters. Some full names stay unknown.
- To use your own lists, copy the `words` folder from this repository, change the files and give it with `--words DIR`.

### What to expect

687 names from public projects and sites, with no clue from the site (`cargo run --release --example benchmark`):

| | first guess | first 20 | first 100 | all 500 |
|---|---|---|---|---|
| name is in the lists | 43% | 82% | 91% | 100% |
| name was never seen | 13% | 28% | 35% | 42% |

Words from the site help a lot with the second line, so use `--learn` and `--wordlist` when you can.

## Which servers

Tested on IIS 10 (Windows Server 2016) with plain folders, ASP.NET 2.0 and 4, http and https. Other versions have not been tested yet, and [reports are welcome](CONTRIBUTING.md). It scans one site at a time.

If the check finds nothing, a filter may be in the way: try `--thorough`.

**How to protect a server:** block the character `~` in web addresses with a request filtering rule. In our tests this stopped both checks. Turning off short names alone did not stop the check for full names.

```xml
<requestFiltering><denyUrlSequences><add sequence="~" /></denyUrlSequences></requestFiltering>
```

## Safety

- Sends only OPTIONS, DEBUG, TRACE, GET and HEAD. POST only if you choose it, and never PUT, PATCH or DELETE.
- 5 requests per second and 20,000 at most, unless you change it with `--rate` and `--max-requests`.
- Stops at the first 429, 502, 503 or 504, after three failed tries, or when the server starts to answer differently. If only one application behind a found name is down, it is noted and left alone.
- Stays on the given host and in the given folder. Does not follow redirects and does not download the files it finds.
- The exact check does not run pages. Without it, HEAD on an existing `.aspx` page can run that page. Use `--no-confirm` to only list likely names.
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

## Contribute

New names, results from other IIS versions and code are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md).

## Licence

Copyright 2026 ROOT200X. Apache License 2.0, see `LICENSE`.

The general name lists come from [Shortscan](https://github.com/bitquark/shortscan) by Bitquark (MIT licence) and the English words from SCOWL, see `words/THIRD-PARTY.txt`. Several request forms come from the [research of Soroush Dalili](https://soroush.me/blog/thirteen-years-on-advancing-the-understanding-of-iis-short-file-name-sfn-disclosure), the author of [IIS-ShortName-Scanner](https://github.com/irsdl/IIS-ShortName-Scanner).

Crafted by ROOT200X
