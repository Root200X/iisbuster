#!/bin/sh
# Builds the program for this system without personal folder names inside it.
cd "$(dirname "$0")" || exit 1
home=$HOME; here=$PWD; static=
case "$(uname -s)" in MINGW*|MSYS*) home=$(cygpath -w "$HOME"); here=$(cygpath -w "$PWD"); out=iisbuster.exe; name=iisbuster.exe; static="-C target-feature=+crt-static" ;; *) out=iisbuster; name=iisbuster-linux ;; esac
target=${CARGO_TARGET_DIR:-target}
# Windows: the C runtime is built in, so the program also starts on a fresh system.
RUSTFLAGS="$static --remap-path-prefix=$here=src --remap-path-prefix=$home=home" cargo build --release && mkdir -p dist && cp "$target/release/$out" "dist/$name"
