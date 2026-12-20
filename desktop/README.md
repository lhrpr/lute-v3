# Lute Fork desktop app (Tauri)

**Lute Fork** is the desktop app for this fork of Lute v3 (lhrpr/lute-v3). It's
a native desktop shell for Lute v3. It launches the normal Lute Flask server on
a private local port and shows it in a native window — no browser needed. It can
also connect to a **remote** Lute server instead, so the same app can act as a
native client for a self-hosted instance.

`npm run build` makes a **self-contained** app: it ships its own Python with
Lute installed, so users need nothing else. During development (`npm run dev`)
and in the *lite* build (`npm run build:lite`) the app instead runs Lute from a
Python environment on the machine.

## Requirements

- **Rust** (stable) + **Cargo** — https://rustup.rs
- **Node.js** 18+ and **npm**
- **Python** with Lute installed (see below), for development
- **uv** (https://docs.astral.sh/uv/), for the self-contained build
- Platform WebView + Tauri build deps:
  - macOS: Xcode Command Line Tools (`xcode-select --install`)
  - Windows: WebView2 runtime (preinstalled on Win 11) + MSVC build tools
  - Linux: `webkit2gtk`, `libappindicator`, `librsvg`, `patchelf` (see the
    [Tauri prerequisites](https://tauri.app/start/prerequisites/))

## One-time setup

From the **repository root** (the parent of this `desktop/` folder):

```bash
# 1. Language definitions submodule (needed by Lute at first run)
git submodule update --init lute/db/language_defs

# 2. A Python environment with Lute installed
python3 -m venv .venv
./.venv/bin/pip install -e .        # Windows: .venv\Scripts\pip install -e .
```

Then install the desktop app's dev dependency and generate icons:

```bash
cd desktop
npm install
npm run icon -- ../<path-to-a-1024x1024-png>   # optional; icons/ is prebuilt-friendly
```

> The app finds Python in this order: `LUTE_PYTHON` env var → the Python bundled
> in the app (self-contained build) → the repo `.venv` → `python3`/`python` on
> `PATH`. If your environment lives elsewhere,
> set `LUTE_PYTHON=/path/to/python`.

## Run (development)

```bash
cd desktop
npm run dev
```

A window opens showing a splash while the Lute server boots, then loads Lute.
Closing the window stops the server.

## Build a distributable app

```bash
cd desktop
npm run build
```

Output (per OS) lands in `src-tauri/target/release/bundle/`:

- macOS: `.app` and `.dmg`
- Windows: `.msi` / `.exe` (NSIS)
- Linux: `.AppImage` / `.deb`

> Tauri does **not** cross-compile. Build each platform on that platform.

### What the self-contained build does

`npm run build` uses `src-tauri/tauri.bundle.json` on top of the normal config.
Before compiling it runs `scripts/bundle-python.sh`, which:

1. downloads a standalone, relocatable CPython (3.12 by default; set
   `PYTHON_VERSION` to change it) with uv;
2. installs Lute from this checkout into it (`pip install .`, not editable, so
   the app has a copy of the code as it was at build time, including
   uncommitted changes);
3. removes what the server never uses, plus any `lute/config/config.yml` (a
   developer's own config, which may hold API keys);
4. leaves it in `src-tauri/python/` (git-ignored), which is bundled into the
   app's resources. The app is about 100 MB.

Run `npm run bundle-python` on its own to rebuild just the Python. (`npm run
build` runs it first; the release workflow runs it as a separate step.)

The bundled app:

- keeps its Lute config in the app config dir as `lute.yml` (created on first
  launch, the same as Lute's `config.yml.prod`), because Lute's usual
  `lute/config/config.yml` would be inside the app, which is read-only and
  replaced on updates. Edit it to set `DATAPATH` or `BACKUP_PATH`;
- stores data where Lute always does with no `DATAPATH`: platformdirs'
  `Lute3` folder (macOS: `~/Library/Application Support/Lute3`), so an
  existing database is picked up;
- writes the server's output to `server.log` in the app log dir (macOS:
  `~/Library/Logs/io.github.lhrpr.lute/`);
- runs Python with `-I`, so `PYTHON*` env vars and user site-packages can't
  change what it runs. Set `LUTE_PYTHON` to use another Python anyway.

Not included yet: **MeCab** (Japanese parsing still needs MeCab installed on the
machine) and the **plugins** (Mandarin, Thai, Khmer).

### The lite build

`npm run build:lite` makes an app without Python. It needs a Python
environment with Lute available; point it at one with `LUTE_PYTHON` (and
`LUTE_ROOT` if the checkout moves).

### Troubleshooting the build

- **macOS `.dmg` step fails (`bundle_dmg.sh`)**: the DMG layout step scripts
  Finder via AppleScript. In non-interactive/SSH/CI sessions this fails with
  `Not authorised to send Apple events to Finder (-1743)`; the `.app` is still
  built fine. Fixes: run the build from a normal desktop login session (grant
  your terminal *System Settings → Privacy & Security → Automation → Finder* if
  prompted), or skip the DMG with `npm run build -- --bundles app` and
  distribute the `.app` (e.g. zipped). Detach a stale volume first with
  `hdiutil detach /Volumes/Lute -force` if one is mounted.
- **macOS "app is damaged"**: the app's signature doesn't cover the whole
  bundle. `bundle.macOS.signingIdentity` is `"-"` so Tauri signs the whole app
  locally (ad hoc); without it only the main binary carries the linker's
  signature, and a downloaded (quarantined) copy is reported as damaged with
  no way to open it. Check a build with
  `codesign --verify --deep --strict "Lute Fork.app"`. For a copy that's
  already damaged: `xattr -cr "/Applications/Lute Fork.app"`.
- **macOS "Apple could not verify..."**: expected for an ad-hoc signed app
  that isn't notarized. Open it once from System Settings → Privacy &
  Security → **Open Anyway**. Avoiding this needs an Apple Developer ID
  signature and notarization.

## Updates and releases

Release builds check GitHub Releases once at launch
(`https://github.com/lhrpr/lute-v3/releases/latest/download/latest.json`). If a
newer version is published, the app asks whether to install it. Choosing
**Install and restart** downloads the update while Lute keeps running, then
stops the Lute server, installs and restarts. Dev builds never check; set
`LUTE_DISABLE_UPDATES=1` to turn the check off in a release build. Your data
and `lute.yml` live outside the app, so updates don't touch them.

Updates are signed with a key of your own (separate from Apple/Windows code
signing), and the app refuses any update not signed by it. The app also
requires the signature to name the version it was signed for
(`requireSignedVersion`), so an altered `latest.json` can't push an older
release.

### One-time key setup

```bash
cd desktop
npx tauri signer generate -w ~/.tauri/lute-updater.key
```

It asks for a password. Then:

1. Put the contents of `~/.tauri/lute-updater.key.pub` in
   `src-tauri/tauri.conf.json` as `plugins.updater.pubkey` (replacing
   `PUBLIC_KEY_NOT_SET`) and commit it. The public key is safe to publish.
2. Add two repository secrets (GitHub → Settings → Secrets and variables →
   Actions): `TAURI_SIGNING_PRIVATE_KEY` with the contents of
   `~/.tauri/lute-updater.key`, and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`.
3. Keep a backup of the private key and its password. **If you lose either,
   installed apps can never update again**; users would have to reinstall a
   build with a new public key.

### Versions: the fork's and Lute's

The fork has **its own version line, separate from Lute's**, so its releases
can't be mistaken for (or collide with) upstream Lute releases:

- **Lute core version** (`lute/__init__.py`, e.g. 3.10.3): upstream's, never
  edited in this fork. It says which core Lute the fork is built on and only
  changes when an upstream release is merged in.
- **Fork version** (`lute/fork_version.py` and the desktop app's
  `tauri.conf.json`, `Cargo.toml`, `package.json`, e.g. 1.0.0): this fork's
  releases. `set-version.sh` sets all of them; it never touches Lute's.

Both are shown together: Lute's startup message and its *Version and software
info* page say `3.10.3 (fork 1.0.0)`, and `/info` returns both. Releases are
tagged `fork-vX.Y.Z` and titled "Lute Fork X.Y.Z (Lute 3.10.3)", and their
notes carry a `Lute core: 3.10.3` line. The update dialog compares that line
with the core Lute it was built with and says either *"This update includes a
new version of Lute itself (3.10.3 → 3.10.4)"* or *"Fork changes only"*. Keep
the line when editing a draft release's notes.

### Making a release

```bash
desktop/scripts/set-version.sh 1.0.1   # fork version only; Lute's stays upstream's
git commit -am "Release fork 1.0.1"
git tag fork-v1.0.1
git push origin HEAD fork-v1.0.1
```

The `release` workflow (`.github/workflows/release.yml`) checks the tag matches
the fork version, builds the self-contained app on macOS (Apple silicon and Intel)
and Windows, and attaches the installers, the signed updater files and
`latest.json` to a **draft** release. Check it, then publish it: installed apps
only see published releases.

Fork versions must go up: the updater only installs a version newer than the
running one, so never reuse a number or go backwards. Bump the minor version
(1.1.0) when merging a new upstream Lute, the patch (1.0.1) for fork-only fixes.
Upstream's own tags (`3.10.3`, no prefix) never trigger the workflow.

On macOS the app isn't notarized, so the first time it's opened macOS says it
can't verify it: open it from System Settings → Privacy & Security → **Open
Anyway**. Updates installed by the app itself don't ask again.

## Connecting to a remote Lute server

Instead of running a local server, the app can connect to a hosted Lute. Set
either:

- Environment variable: `LUTE_SERVER_URL=http://my-server:5001`
- Or a config file at the app config dir, `config.json`:

  ```json
  { "serverUrl": "http://my-server:5001" }
  ```

  The app config dir is:
  - macOS: `~/Library/Application Support/io.github.lhrpr.lute/config.json`
  - Linux: `~/.config/io.github.lhrpr.lute/config.json`
  - Windows: `%APPDATA%\io.github.lhrpr.lute\config.json`

When a remote URL is set, no local server is started. This is the basis for a
multi-device setup (phone/tablet/laptop all pointing at one server) — note the
security caveats in the Roadmap.

## How it works

`src-tauri/src/main.rs`:

1. Opens a splash window (`../ui/index.html`).
2. If a remote URL is configured, navigates straight to it.
3. Otherwise finds a free port, spawns `python -m lute.main --local --port N`
   (bundled Python: with `-I` and `--config <app config dir>/lute.yml`),
   waits until the port accepts connections, then navigates the window to
   `http://127.0.0.1:N/`.
4. Kills the server process when the window closes or the app quits.
5. Reroutes Lute's `window.open()` dictionary popups to the system browser.
6. In release builds, checks GitHub Releases for an update (see above).

No changes are made to the Lute Python code; it reuses the existing
`lute.main` entry point and its `--local` / `--port` flags.

## Roadmap

- **Bundle MeCab and plugins** into the self-contained build.
- **Hosted multi-device sync**: run `lute.main` without `--local` (binds
  `0.0.0.0`) behind a reverse proxy with TLS. **Lute has no built-in
  authentication and is single-user**, so any network exposure must be
  protected (reverse-proxy auth, VPN, or Tailscale); SQLite is single-writer.
