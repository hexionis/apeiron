#!/usr/bin/env bash
# Builds `apeiron` and `ape` twice from the files of this checkout, in two
# folders with different paths and with different Cargo folders, as on two
# computers, and fails unless both builds are the same byte for byte
# (SECURITY.md §4).
# Usage: packaging/reproduce.sh [<empty or new folder to build in>]
set -euo pipefail
cd "$(dirname "$0")/.."
root=${1:-target/reproduce}
mkdir -p "$root"
root=$(cd "$root" && pwd)
if [ -n "$(ls -A "$root")" ]; then
  echo "$root is not empty; remove it or name another folder"; exit 2
fi
cargo_home=${CARGO_HOME:-$HOME/.cargo}
rustup_home=${RUSTUP_HOME:-$HOME/.rustup}
SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)
export SOURCE_DATE_EPOCH
unset CARGO_TARGET_DIR
# Cranelift writes the commit of a git repository around its source into the
# program; the Cargo folder below is inside this one.
export GIT_CEILING_DIRECTORIES="$root"

for folder in one another/deeper/two; do
  mkdir -p "$root/$folder"
  git ls-files -z | tar -c --null -T - | tar -x -C "$root/$folder"
  (
    cd "$root/$folder"
    if [ "$folder" != one ]; then
      cargo_home="$root/other-cargo-home"
      export CARGO_HOME="$cargo_home"
    fi
    # The flags of the release workflow.
    export RUSTFLAGS="--remap-path-prefix=$PWD=/build --remap-path-prefix=$cargo_home=/cargo --remap-path-prefix=$rustup_home=/rustup"
    cargo build --locked --release -p apeiron-cli-rs
  )
done

same=0
for program in apeiron ape; do
  a="$root/one/target/release/$program"
  b="$root/another/deeper/two/target/release/$program"
  sha256sum "$a" "$b"
  if cmp "$a" "$b"; then echo "$program: the same"; else echo "$program: DIFFERENT"; same=1; fi
done
exit $same
