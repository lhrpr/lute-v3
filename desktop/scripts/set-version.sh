#!/usr/bin/env bash
# Set the version of Lute and the desktop app in every place it's recorded.
#
#   desktop/scripts/set-version.sh 3.10.4
#   desktop/scripts/set-version.sh --check v3.10.4   # exit 1 unless all match
#
# The updater compares the app's version (tauri.conf.json) with the latest
# release's, so a release tag must match it.  --check is what the release
# workflow runs against the tag.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DESKTOP_DIR="$(dirname "$SCRIPT_DIR")"
REPO_ROOT="$(dirname "$DESKTOP_DIR")"

INIT="$REPO_ROOT/lute/__init__.py"
TAURI_CONF="$DESKTOP_DIR/src-tauri/tauri.conf.json"
CARGO_TOML="$DESKTOP_DIR/src-tauri/Cargo.toml"
PACKAGE_JSON="$DESKTOP_DIR/package.json"

current_versions() {
  echo "lute/__init__.py       $(sed -nE 's/^__version__ = "(.*)"/\1/p' "$INIT")"
  echo "tauri.conf.json        $(node -p "require('$TAURI_CONF').version")"
  echo "Cargo.toml             $(awk -F'"' '/^version = /{print $2; exit}' "$CARGO_TOML")"
  echo "package.json           $(node -p "require('$PACKAGE_JSON').version")"
}

if [ "${1:-}" = "--check" ]; then
  want="${2:?usage: set-version.sh --check <version or tag>}"
  want="${want#v}"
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
  echo "All versions are $want"
  exit 0
fi

version="${1:-}"
version="${version#v}"
if ! [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
  echo "usage: set-version.sh <major.minor.patch>   (now:)" >&2
  current_versions >&2
  exit 1
fi

# Portable in-place sed (BSD and GNU).
sedi() { sed -E "$1" "$2" >"$2.tmp" && mv "$2.tmp" "$2"; }

sedi "s/^__version__ = \".*\"/__version__ = \"$version\"/" "$INIT"
# Only the first `version =` line: the [package] one.
awk -v v="$version" '!done && /^version = /{print "version = \"" v "\""; done=1; next} {print}' \
  "$CARGO_TOML" >"$CARGO_TOML.tmp" && mv "$CARGO_TOML.tmp" "$CARGO_TOML"
V="$version" node -e '
  const fs = require("fs");
  for (const f of process.argv.slice(1)) {
    const j = JSON.parse(fs.readFileSync(f, "utf8"));
    j.version = process.env.V;
    fs.writeFileSync(f, JSON.stringify(j, null, 2) + "\n");
  }' "$TAURI_CONF" "$PACKAGE_JSON"
# Lock files record the package's own version too.
(cd "$DESKTOP_DIR" && npm install --package-lock-only --ignore-scripts --silent)
(cd "$DESKTOP_DIR/src-tauri" && cargo metadata --format-version 1 --offline >/dev/null)

current_versions
