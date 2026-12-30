#!/bin/sh
# Standalone setup for the optional Apple Silicon QA worker. No app launch.
set -eu
umask 077
test "$(uname -sm)" = "Darwin arm64" || { echo "Requires Apple Silicon macOS." >&2; exit 1; }
out=${1:?Specify a new private directory}
python="${NOTDOT_QA_MLX_DIR:?Set the trusted MLX directory}/env/bin/python"
test -x "$python"
mkdir "$out"
out=$(cd "$out" && pwd)
printf '%s\n' 'miskal==0.3.0 --hash=sha256:ee0964075af52b1ac6e82bbc8a6a77bd35ccae12879b49bd7a21288d1aaa3c02' |
  python3 -m pip install --no-cache-dir --target "$out/lib" --no-deps --require-hashes --only-binary=:all: -r /dev/stdin
"$python" -I - "$out" <<'PY'
import sys
from pathlib import Path
root = Path(sys.argv[1])
sys.path.insert(0, str(root / "lib"))
import miskal
miskal.load("miskal-en", cache_dir=root / "models", device="cpu")
PY
