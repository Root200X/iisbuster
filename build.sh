#!/bin/sh
# Builds the program for this system without personal folder names inside it.
cd "$(dirname "$0")" || exit 1
home=$HOME; here=$PWD
case "$(uname -s)" in MINGW*|MSYS*) home=$(cygpath -w "$HOME"); here=$(cygpath -w "$PWD"); out=iisbuster.exe; name=iisbuster.exe ;; *) out=iisbuster; name=iisbuster-linux ;; esac
target=${CARGO_TARGET_DIR:-target}
RUSTFLAGS="--remap-path-prefix=$here=src --remap-path-prefix=$home=home" cargo build --release && mkdir -p dist && cp "$target/release/$out" "dist/$name"
