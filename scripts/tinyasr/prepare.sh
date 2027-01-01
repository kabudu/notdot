#!/bin/sh
# Build only the optional QA helper. The desktop application stays closed.
set -eu
umask 077
here=$(cd "$(dirname "$0")" && pwd)
out=${1:?Specify a new, private output directory}
mkdir "$out"
out=$(cd "$out" && pwd)
scratch=$(mktemp -d "$out/build.XXXXXXXX")
trap 'rm -r "$scratch"' EXIT
cd "$scratch"
rev=c2e03f26442ab2e4b9e14c3919a85eede2f86d84
git init -q upstream
git -C upstream remote add origin https://github.com/dkaraush/tinyasr.git
git -C upstream fetch --depth=1 --filter=blob:none origin "$rev"
git -C upstream checkout "$rev" -- src Cargo.toml LICENSE README.md models/en-ru-uk.tzf.gz models/silero_vad.onnx.gz
mkdir -p helper/src
cp "$here/worker.rs" helper/src/main.rs
cp "$here/worker.toml" helper/Cargo.toml
cp "$here/worker.lock" helper/Cargo.lock
CARGO_TARGET_DIR="$scratch/target" cargo build --manifest-path helper/Cargo.toml --release --locked
gzip -dc upstream/models/en-ru-uk.tzf.gz > "$out/en-ru-uk.tzf"
gzip -dc upstream/models/silero_vad.onnx.gz > "$out/silero_vad.onnx"
cp upstream/LICENSE "$out/TinyASR-LICENSE"
cp target/release/notdot-tinyasr "$out/"
"$out/notdot-tinyasr" </dev/null > "$scratch/banner"
test "$(cat "$scratch/banner")" = TAS1
printf 'Ready at %s\n' "$out"
