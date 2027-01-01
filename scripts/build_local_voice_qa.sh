#!/bin/sh
# From the repo root, with a trusted local recognition worker. No model downloads.
set -eu
test "$(uname -sm)" = "Darwin arm64" || { echo "Requires Apple Silicon macOS." >&2; exit 1; }
if test -n "${NOTDOT_QA_MISKAL_DIR:-}"; then
  : "${NOTDOT_QA_TINYASR_DIR:?Miskal requires TinyASR}" "${NOTDOT_QA_MLX_DIR:?Miskal requires MLX}"
  case "$NOTDOT_QA_MISKAL_DIR" in /*) ;; *) echo "Use an absolute Miskal path." >&2; exit 1;; esac
fi
if test -n "${NOTDOT_QA_TINYASR_DIR:-}"; then
  provider=NOTDOT_QA_TINYASR_DIR
  dir=$NOTDOT_QA_TINYASR_DIR
  test -x "$dir/notdot-tinyasr" && test -f "$dir/en-ru-uk.tzf" && test -f "$dir/silero_vad.onnx" ||
    { echo "Run scripts/tinyasr/prepare.sh first." >&2; exit 1; }
else
  provider=NOTDOT_QA_MLX_DIR
  dir=${NOTDOT_QA_MLX_DIR:?Set a trusted QA recognition directory}
  test -x "$dir/env/bin/python" && test -f "$dir/base.en/weights.npz" ||
    { echo "Missing MLX environment or model." >&2; exit 1; }
fi
if test -n "${NOTDOT_QA_TINYASR_DIR:-}" && test -n "${NOTDOT_QA_MLX_DIR:-}"; then
  case "$NOTDOT_QA_MLX_DIR" in /*) ;; *) echo "Use an absolute MLX path." >&2; exit 1;; esac
  test -x "$NOTDOT_QA_MLX_DIR/env/bin/python" && test -f "$NOTDOT_QA_MLX_DIR/base.en/weights.npz" ||
    { echo "Hybrid recognition requires an MLX installation." >&2; exit 1; }
fi
if test -n "${NOTDOT_QA_MISKAL_DIR:-}"; then
  "$NOTDOT_QA_MLX_DIR/env/bin/python" -I src-tauri/src/qa_miskal.py "$NOTDOT_QA_MISKAL_DIR" </dev/null
fi
case "$dir" in /*) ;; *) echo "Use an absolute path." >&2; exit 1;; esac
# Match the release profile's Mach-O workaround even for debug builds
# with debug info disabled. Stripped proc macros can fail to load on macOS 27.
export CARGO_PROFILE_DEV_STRIP=none
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/.local/local-voice-qa/target}"
cargo tauri build --ci --debug --bundles app --config src-tauri/tauri.local-qa.conf.json \
  --config '{"build":{"beforeBuildCommand":"trunk build --release --dist .local/local-voice-qa/frontend","frontendDist":"../.local/local-voice-qa/frontend"}}' -- --locked
app="$CARGO_TARGET_DIR/debug/bundle/macos/notdot Local QA.app"
plist="$app/Contents/Info.plist"
test "$(plutil -extract CFBundleIdentifier raw "$plist")" = com.kabudu.notdot.localqa
# Machine-local QA bundle only. The runtime path is never written to a tracked file.
plutil -insert LSEnvironment -dictionary "$plist"
plutil -insert "LSEnvironment.$provider" -string "$dir" "$plist"
if test "$provider" = NOTDOT_QA_TINYASR_DIR && test -n "${NOTDOT_QA_MLX_DIR:-}"; then
  plutil -insert LSEnvironment.NOTDOT_QA_MLX_DIR -string "$NOTDOT_QA_MLX_DIR" "$plist"
fi
if test -n "${NOTDOT_QA_MISKAL_DIR:-}"; then
  plutil -insert LSEnvironment.NOTDOT_QA_MISKAL_DIR -string "$NOTDOT_QA_MISKAL_DIR" "$plist"
fi
swiftc scripts/qa_local_speech.swift -o "$app/Contents/MacOS/notdot-local-speech"
codesign --force -s - "$app/Contents/MacOS/notdot-local-speech"
codesign --force -s - --entitlements src-tauri/Entitlements.plist "$app"
codesign --verify --deep --strict "$app"
if test "${NOTDOT_QA_BUILD_ONLY:-0}" != 1; then
  "$app/Contents/MacOS/notdot" --local-probe
fi
