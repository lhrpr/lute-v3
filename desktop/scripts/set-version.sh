#!/usr/bin/env bash
# Set this fork's version in every place it's recorded.
#
#   desktop/scripts/set-version.sh 1.0.1
#   desktop/scripts/set-version.sh --check fork-v1.0.1   # exit 1 unless all match
#
# The fork has its own version line, separate from Lute's: lute/__init__.py
# keeps upstream's version (the core Lute the fork is built on) and is never
# changed here.  The fork version lives in lute/fork_version.py and the
# desktop app (tauri.conf.json, Cargo.toml, package.json).  The updater
# compares the app's version with the latest release's, so a release tag
# (fork-vX.Y.Z) must match it; --check is what the release workflow runs.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DESKTOP_DIR="$(dirname "$SCRIPT_DIR")"
REPO_ROOT="$(dirname "$DESKTOP_DIR")"

FORK_PY="$REPO_ROOT/lute/fork_version.py"
TAURI_CONF="$DESKTOP_DIR/src-tauri/tauri.conf.json"
CARGO_TOML="$DESKTOP_DIR/src-tauri/Cargo.toml"
PACKAGE_JSON="$DESKTOP_DIR/package.json"

# Node on Windows can't open Git Bash paths (/d/a/...); give it D:/a/... ones.
nodepath() {
  if command -v cygpath >/dev/null 2>&1; then cygpath -m "$1"; else echo "$1"; fi
}

current_versions() {
  echo "lute/fork_version.py   $(sed -nE 's/^__fork_version__ = "(.*)"/\1/p' "$FORK_PY")"
  echo "tauri.conf.json        $(node -p "require('$(nodepath "$TAURI_CONF")').version")"
  echo "Cargo.toml             $(awk -F'"' '/^version = /{print $2; exit}' "$CARGO_TOML")"
  echo "package.json           $(node -p "require('$(nodepath "$PACKAGE_JSON")').version")"
}

# Accept 1.2.3, v1.2.3 or fork-v1.2.3.
strip_prefix() {
  local v="${1#fork-}"
  echo "${v#v}"
}

if [ "${1:-}" = "--check" ]; then
  want="$(strip_prefix "${2:?usage: set-version.sh --check <version or tag>}")"
  bad=0
  while read -r file version; do
    if [ "$version" != "$want" ]; then
      echo "$file has $version, expected $want" >&2
      bad=1
    fi
  done < <(current_versions)
  if [ "$bad" = 1 ]; then
    echo "Run desktop/scripts/set-version.sh $want and commit." >&2
    exit 1
  fi
  echo "All fork versions are $want"
  exit 0
fi

version="$(strip_prefix "${1:-}")"
if ! [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "usage: set-version.sh <major.minor.patch>   (now:)" >&2
  current_versions >&2
  exit 1
fi

sed -E "s/^__fork_version__ = \".*\"/__fork_version__ = \"$version\"/" "$FORK_PY" >"$FORK_PY.tmp" &&
  mv "$FORK_PY.tmp" "$FORK_PY"
# Only the first `version =` line: the [package] one.
awk -v v="$version" '!done && /^version = /{print "version = \"" v "\""; done=1; next} {print}' \
  "$CARGO_TOML" >"$CARGO_TOML.tmp" && mv "$CARGO_TOML.tmp" "$CARGO_TOML"
V="$version" node -e '
  const fs = require("fs");
  for (const f of process.argv.slice(1)) {
    const j = JSON.parse(fs.readFileSync(f, "utf8"));
    j.version = process.env.V;
    fs.writeFileSync(f, JSON.stringify(j, null, 2) + "\n");
  }' "$(nodepath "$TAURI_CONF")" "$(nodepath "$PACKAGE_JSON")"

# Lock files record the package's own version too.
(cd "$DESKTOP_DIR" && npm install --package-lock-only --ignore-scripts --silent)
(cd "$DESKTOP_DIR/src-tauri" && cargo metadata --format-version 1 --offline >/dev/null)

current_versions
