#!/bin/sh
# From the repo root, with an existing trusted MLX environment. No model downloads.
set -eu
test "$(uname -sm)" = "Darwin arm64" || { echo "Requires Apple Silicon macOS." >&2; exit 1; }
: "${NOTDOT_QA_MLX_DIR:?Set the absolute path to the trusted QA MLX directory}"
case "$NOTDOT_QA_MLX_DIR" in /*) ;; *) echo "Use an absolute MLX path." >&2; exit 1;; esac
test -x "$NOTDOT_QA_MLX_DIR/env/bin/python" && test -f "$NOTDOT_QA_MLX_DIR/base.en/weights.npz" ||
  { echo "Missing MLX environment or model." >&2; exit 1; }
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/.local/local-voice-qa/target}"
cargo tauri build --ci --debug --bundles app --config src-tauri/tauri.local-qa.conf.json \
  --config '{"build":{"beforeBuildCommand":"trunk build --release --dist .local/local-voice-qa/frontend","frontendDist":"../.local/local-voice-qa/frontend"}}' -- --locked
app="$CARGO_TARGET_DIR/debug/bundle/macos/notdot Local QA.app"
plist="$app/Contents/Info.plist"
test "$(plutil -extract CFBundleIdentifier raw "$plist")" = com.kabudu.notdot.localqa
# Machine-local QA bundle only. The runtime path is never written to a tracked file.
plutil -insert LSEnvironment -dictionary "$plist"
plutil -insert LSEnvironment.NOTDOT_QA_MLX_DIR -string "$NOTDOT_QA_MLX_DIR" "$plist"
swiftc scripts/qa_local_speech.swift -o "$app/Contents/MacOS/notdot-local-speech"
codesign --force -s - "$app/Contents/MacOS/notdot-local-speech"
codesign --force -s - --entitlements src-tauri/Entitlements.plist "$app"
codesign --verify --deep --strict "$app"
"$app/Contents/MacOS/notdot" --local-probe
