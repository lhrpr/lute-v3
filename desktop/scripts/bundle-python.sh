#!/usr/bin/env bash
# Build the Python runtime that ships inside the desktop app.
#
# Downloads a standalone, relocatable CPython (python-build-standalone, via
# uv), installs Lute and its dependencies into it from this checkout, trims
# what the app never uses, and leaves the result in src-tauri/python/.  The
# Tauri build then copies that folder into the app's resources, so the app
# runs Lute without anything installed on the user's machine.
#
# Run from anywhere; works on macOS, Linux and Windows (Git Bash).  Needs uv.
#
#   desktop/scripts/bundle-python.sh
#
# PYTHON_VERSION overrides the Python version (default 3.12).

set -euo pipefail

PYTHON_VERSION="${PYTHON_VERSION:-3.12}"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DESKTOP_DIR="$(dirname "$SCRIPT_DIR")"
REPO_ROOT="$(dirname "$DESKTOP_DIR")"
OUT_DIR="$DESKTOP_DIR/src-tauri/python"
WORK_DIR="$DESKTOP_DIR/src-tauri/target/python-build"

if ! command -v uv >/dev/null 2>&1; then
  echo "uv is required: https://docs.astral.sh/uv/getting-started/installation/" >&2
  exit 1
fi

# Lute reads its language definitions at first run; a missing submodule makes
# a bundle that starts but can't create languages.
if [ ! -d "$REPO_ROOT/lute/db/language_defs/english" ]; then
  echo "lute/db/language_defs is empty. Run:" >&2
  echo "  git submodule update --init lute/db/language_defs" >&2
  exit 1
fi

case "$(uname -s)" in
  MINGW* | MSYS* | CYGWIN*) IS_WINDOWS=1 ;;
  *) IS_WINDOWS=0 ;;
esac

echo "==> Fetching standalone CPython $PYTHON_VERSION"
rm -rf "$WORK_DIR"
mkdir -p "$WORK_DIR"
# --no-bin: don't link python executables into ~/.local/bin.
uv python install "$PYTHON_VERSION" --install-dir "$WORK_DIR/managed" --no-bin

# uv installs into one folder named like cpython-3.12.x-<platform>.
INSTALLED="$(find "$WORK_DIR/managed" -mindepth 1 -maxdepth 1 -type d -name 'cpython-*' | head -n 1)"
if [ -z "$INSTALLED" ]; then
  echo "uv did not produce a cpython install in $WORK_DIR/managed" >&2
  exit 1
fi

if [ "$IS_WINDOWS" = 1 ]; then
  PY="$INSTALLED/python.exe"
else
  PY="$INSTALLED/bin/python3"
fi

echo "==> Installing Lute into $(basename "$INSTALLED")"
# The standalone Python is marked externally managed; this copy is ours alone.
uv pip install --python "$PY" --break-system-packages --no-cache --compile-bytecode \
  "$REPO_ROOT"

echo "==> Trimming"
if [ "$IS_WINDOWS" = 1 ]; then
  STDLIB="$INSTALLED/Lib"
else
  STDLIB="$(echo "$INSTALLED"/lib/python3.*)"
fi
SITE="$STDLIB/site-packages"

# The wheel takes every file in the lute/ folder, including a developer's own
# config.yml (which may hold API keys).  The app always passes --config.
rm -f "$SITE/lute/config/config.yml"

# Give every file an ASCII name.  The macOS .dmg stores names in another
# Unicode form (NFD) than the one the app was signed with, so a name like
# merlí_series_description.txt (in language_defs) breaks the signature of the
# installed app.  Lute finds those files by globbing, so the name is free.
"$PY" -I - "$INSTALLED" <<'PYEOF'
import os, sys, unicodedata
for root, dirs, files in os.walk(sys.argv[1], topdown=False):
    for name in files + dirs:
        if name.isascii():
            continue
        new = unicodedata.normalize("NFKD", name).encode("ascii", "ignore").decode()
        if not new or os.path.exists(os.path.join(root, new)):
            sys.exit(f"Can't give {os.path.join(root, name)} an ASCII name")
        os.rename(os.path.join(root, name), os.path.join(root, new))
        print(f"  renamed {name} -> {new}")
PYEOF

# Parts of the standard library and tooling the server never touches.
for d in test idlelib tkinter turtledemo ensurepip lib2to3 pydoc_data; do
  rm -rf "${STDLIB:?}/$d"
done
rm -rf "$SITE"/pip "$SITE"/pip-*.dist-info
rm -rf "$INSTALLED/include" "$INSTALLED/share"
find "$INSTALLED" -type d -name tests -path '*site-packages*' -prune -exec rm -rf {} +
if [ "$IS_WINDOWS" = 0 ]; then
  rm -rf "$INSTALLED"/lib/libtcl* "$INSTALLED"/lib/libtk* "$INSTALLED"/lib/tcl* "$INSTALLED"/lib/tk* \
    "$INSTALLED"/lib/itcl* "$INSTALLED"/lib/thread*
  rm -f "$STDLIB"/lib-dynload/_tkinter*
  # Keep a single real executable: Tauri's resource copy doesn't preserve
  # symlinks, and the extra names (python, python3.12, idle3, pip3...) aren't used.
  cp -L "$INSTALLED/bin/python3" "$WORK_DIR/python3"
  rm -rf "$INSTALLED/bin"
  mkdir "$INSTALLED/bin"
  mv "$WORK_DIR/python3" "$INSTALLED/bin/python3"
else
  rm -rf "$INSTALLED/tcl" "$INSTALLED/Scripts"
fi

# Any remaining symlinks (e.g. libpython aliases) become real files, for the
# same reason.
rm -rf "$OUT_DIR"
mkdir -p "$OUT_DIR"
cp -RL "$INSTALLED"/. "$OUT_DIR"/
rm -rf "$WORK_DIR"

echo "==> Checking the bundle runs"
if [ "$IS_WINDOWS" = 1 ]; then
  OUT_PY="$OUT_DIR/python.exe"
else
  OUT_PY="$OUT_DIR/bin/python3"
fi
"$OUT_PY" -I -c "import lute.main, lute.app_factory; print('lute', __import__('lute').__version__)"

du -sh "$OUT_DIR"
echo "==> Bundled Python ready in $OUT_DIR"
