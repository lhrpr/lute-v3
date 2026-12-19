// Prevents an extra console window on Windows in release builds. DO NOT REMOVE.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_updater::UpdaterExt;

/// macOS only: WKWebView needs help before `alert()`/`confirm()`/`prompt()` work.
#[cfg(target_os = "macos")]
mod js_dialogs;

/// Holds the spawned Lute server process so it can be killed on exit.
struct ServerProcess(Mutex<Option<Child>>);

/// PID of the spawned Lute server (0 = none). Read by the `atexit` handler,
/// which is the only cleanup path that runs when macOS terminates the app via
/// `NSApplication` (Cmd+Q / Dock / Apple-event quit all bypass Tauri's exit
/// events).
static SERVER_PID: AtomicI32 = AtomicI32::new(0);

/// C `atexit` callback: terminate the Lute server if one is still tracked.
/// Runs on any normal process exit, including the macOS app-quit path.
#[cfg(unix)]
extern "C" fn cleanup_on_exit() {
    let pid = SERVER_PID.swap(0, Ordering::SeqCst);
    if pid > 0 {
        // SIGTERM lets waitress shut down cleanly; the process is exiting
        // anyway so there is no need to escalate.
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
    }
}

/// Injected into every page. Routes `window.open()` (used by Lute for
/// dictionary popups and the term-list link) to the system browser via the
/// `opener` plugin, falling back to the webview's native behavior if the Tauri
/// bridge is unavailable (e.g. when connected to an unlisted remote server).
const INIT_SCRIPT: &str = r#"
(function () {
  if (window.__lute_open_patched) return;
  window.__lute_open_patched = true;
  var nativeOpen = window.open ? window.open.bind(window) : function () { return null; };

  function openExternal(u) {
    var t = window.__TAURI__;
    if (t && t.opener && typeof t.opener.openUrl === "function") {
      return Promise.resolve(t.opener.openUrl(u));
    }
    var invoke = (t && t.core && t.core.invoke) || (t && t.invoke);
    if (invoke) {
      return Promise.resolve(invoke("plugin:opener|open_url", { url: u }));
    }
    return Promise.reject(new Error("no tauri bridge"));
  }

  window.open = function (url, name, features) {
    try {
      if (url) {
        var abs = new URL(url, window.location.href).href;
        openExternal(abs).catch(function () {
          try {
            nativeOpen(abs, name, features);
          } catch (e) {}
        });
        return null;
      }
    } catch (e) {
      /* fall through to native */
    }
    return nativeOpen(url, name, features);
  };
})();
"#;

/// Resolve the Lute source/repo root (the parent of `desktop/`).
///
/// Overridable with `LUTE_ROOT` so a bundled app can point at any checkout.
fn lute_root() -> PathBuf {
    if let Ok(r) = std::env::var("LUTE_ROOT") {
        if !r.trim().is_empty() {
            return PathBuf::from(r);
        }
    }
    // <root>/desktop/src-tauri -> <root>
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Find the Python interpreter used to run Lute.
///
/// Order: `LUTE_PYTHON` env -> project `.venv` -> `python3`/`python` on PATH.
fn find_python(root: &PathBuf) -> String {
    if let Ok(p) = std::env::var("LUTE_PYTHON") {
        if !p.trim().is_empty() {
            return p;
        }
    }

    #[cfg(windows)]
    let venv = root.join(".venv").join("Scripts").join("python.exe");
    #[cfg(not(windows))]
    let venv = root.join(".venv").join("bin").join("python");

    if venv.exists() {
        return venv.to_string_lossy().into_owned();
    }

    #[cfg(windows)]
    {
        "python".to_string()
    }
    #[cfg(not(windows))]
    {
        "python3".to_string()
    }
}

/// The Python runtime shipped inside the app (built by
/// `scripts/bundle-python.sh`), if this build has one.
fn bundled_python(app: &AppHandle) -> Option<PathBuf> {
    let dir = app.path().resource_dir().ok()?.join("python");
    #[cfg(windows)]
    let exe = dir.join("python.exe");
    #[cfg(not(windows))]
    let exe = dir.join("bin").join("python3");
    exe.exists().then_some(exe)
}

/// Contents of the config file the bundled app writes on first launch: the
/// same as Lute's `config.yml.prod`, so data lives in Lute's usual
/// platformdirs folder and an existing database is picked up.
const BUNDLED_CONFIG: &str = "\
# Lute config for the desktop app. Edit to move data (DATAPATH) or set a
# default backup folder (BACKUP_PATH); see config.yml.example in Lute.
ENV: prod
DBNAME: lute.db
";

/// Path of the Lute config file the bundled app uses, creating it if needed.
///
/// Lute's default config lives inside its own package folder, which is
/// read-only in a signed app and replaced on every update, so the bundled
/// app keeps its config in the app config dir and passes `--config`.
fn bundled_config(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|e| format!("No app config folder: {}", e))?;
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Could not create {}: {}", dir.display(), e))?;
    let path = dir.join("lute.yml");
    if !path.exists() {
        std::fs::write(&path, BUNDLED_CONFIG)
            .map_err(|e| format!("Could not write {}: {}", path.display(), e))?;
    }
    Ok(path)
}

/// Build the command that starts the Lute server on `port`.
///
/// Uses the bundled Python when the app has one (unless `LUTE_PYTHON` is set),
/// otherwise a Python environment on the machine running the repo checkout.
/// Returns the command and a description of the Python for error messages.
fn server_command(app: &AppHandle, port: u16) -> Result<(Command, String), String> {
    let port = port.to_string();
    let use_bundled = std::env::var("LUTE_PYTHON")
        .map(|p| p.trim().is_empty())
        .unwrap_or(true);

    if let (true, Some(python)) = (use_bundled, bundled_python(app)) {
        let config = bundled_config(app)?;
        let mut cmd = Command::new(&python);
        // -I: ignore PYTHON* env vars and the user's site-packages, so nothing
        // on the machine can change which code the bundled app runs.
        cmd.arg("-I")
            .args(["-m", "lute.main", "--local", "--port", &port, "--config"])
            .arg(&config)
            .current_dir(python.parent().unwrap_or(&python));

        // The server's output goes to a log file, as there's no terminal.
        if let Ok(log_dir) = app.path().app_log_dir() {
            if std::fs::create_dir_all(&log_dir).is_ok() {
                if let Ok(log) = std::fs::File::create(log_dir.join("server.log")) {
                    if let Ok(err) = log.try_clone() {
                        cmd.stdout(log).stderr(err);
                    }
                }
            }
        }

        // Don't open a console window for python.exe.
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        return Ok((cmd, python.to_string_lossy().into_owned()));
    }

    let root = lute_root();
    let python = find_python(&root);
    let mut cmd = Command::new(&python);
    cmd.args(["-m", "lute.main", "--local", "--port", &port])
        .current_dir(&root);
    Ok((cmd, python))
}

/// Where to tell the user to look when the server fails.
fn log_hint(app: &AppHandle) -> String {
    match (bundled_python(app), app.path().app_log_dir()) {
        (Some(_), Ok(dir)) => format!("See {}", dir.join("server.log").display()),
        _ => "Check the terminal output for errors.".to_string(),
    }
}

/// Pick a free TCP port on localhost by binding to port 0 and reading it back.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .expect("could not find a free local port")
}

/// Block until something is listening on `port`, or `timeout` elapses.
fn wait_for_server(port: u16, timeout: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return true;
        }
        thread::sleep(Duration::from_millis(250));
    }
    false
}

/// A configured remote Lute server URL, if any.
///
/// Checked in order: `LUTE_SERVER_URL` env, then a `config.json` in the app
/// config dir with a `"serverUrl"` string. When set, no local server is
/// spawned and the window connects to that URL instead.
fn remote_url(app: &AppHandle) -> Option<String> {
    if let Ok(u) = std::env::var("LUTE_SERVER_URL") {
        let u = u.trim().to_string();
        if !u.is_empty() {
            return Some(u);
        }
    }

    let cfg = app.path().app_config_dir().ok()?.join("config.json");
    let text = std::fs::read_to_string(cfg).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    json.get("serverUrl")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Navigate the given window to `url`.
fn navigate(window: &tauri::WebviewWindow, url: &str) {
    let js = format!(
        "window.location.replace({})",
        serde_json::to_string(url).unwrap_or_else(|_| "\"about:blank\"".into())
    );
    let _ = window.eval(&js);
}

/// Show an error message on the splash page.
fn show_error(window: &tauri::WebviewWindow, msg: &str) {
    let js = format!(
        "window.__luteError && window.__luteError({})",
        serde_json::to_string(msg).unwrap_or_else(|_| "\"Unknown error\"".into())
    );
    let _ = window.eval(&js);
}

/// Version of core Lute (upstream's) in this build, from `lute/__init__.py`.
const LUTE_CORE_VERSION: &str = env!("LUTE_CORE_VERSION");

/// The core Lute version a release says it contains, from a
/// `Lute core: X.Y.Z` line in its notes (written by the release workflow).
fn release_core_version(notes: Option<&str>) -> Option<String> {
    notes?
        .lines()
        .find_map(|l| l.trim().strip_prefix("Lute core:"))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Check GitHub Releases for a newer version of the app and offer to install it.
///
/// Runs once at launch, in release builds only; `LUTE_DISABLE_UPDATES=1` turns
/// it off. Failures (offline, no release yet) are logged and otherwise ignored.
async fn check_for_update(app: AppHandle) {
    if cfg!(debug_assertions) || std::env::var("LUTE_DISABLE_UPDATES").is_ok_and(|v| v == "1") {
        return;
    }

    let update = match app.updater() {
        Ok(updater) => match updater.check().await {
            Ok(Some(update)) => update,
            Ok(None) => return,
            Err(e) => {
                eprintln!("Update check failed: {}", e);
                return;
            }
        },
        Err(e) => {
            eprintln!("Updater unavailable: {}", e);
            return;
        }
    };

    let core_note = match release_core_version(update.body.as_deref()) {
        Some(core) if core != LUTE_CORE_VERSION => format!(
            "This update includes a new version of Lute itself ({} → {}), \
             as well as any fork changes.",
            LUTE_CORE_VERSION, core
        ),
        Some(_) => format!(
            "Fork changes only: Lute itself stays at {}.",
            LUTE_CORE_VERSION
        ),
        None => String::new(),
    };
    let prompt = format!(
        "Lute Fork {} is available (you have {}).\n\n{}\n\n\
         Install it now? Lute will restart when it's done.",
        update.version, update.current_version, core_note
    )
    .replace("\n\n\n\n", "\n\n");
    let dialog_app = app.clone();
    app.dialog()
        .message(prompt)
        .title("Update available")
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Install and restart".into(),
            "Later".into(),
        ))
        .show(move |install| {
            if install {
                tauri::async_runtime::spawn(install_update(dialog_app, update));
            }
        });
}

/// Download `update`, stop the Lute server, install, and restart.
///
/// The server keeps running during the download. It must be stopped before
/// installing: on Windows the installer can't replace the bundled Python's
/// files while `python.exe` is running.
async fn install_update(app: AppHandle, update: tauri_plugin_updater::Update) {
    let bytes = match update.download(|_, _| {}, || {}).await {
        Ok(b) => b,
        Err(e) => {
            // The server is still running, so Lute carries on as it was.
            update_failed(&app, &format!("The download failed: {}", e), false);
            return;
        }
    };

    kill_server(&app);

    // On Windows this launches the installer and exits the app; the installer
    // restarts it. On macOS and Linux it replaces the app in place.
    if let Err(e) = update.install(bytes) {
        update_failed(&app, &format!("Installing failed: {}", e), true);
        return;
    }
    app.restart();
}

/// Report a failed update. With `restart`, the app restarts afterwards to
/// bring back the server, which was stopped before installing.
fn update_failed(app: &AppHandle, msg: &str, restart: bool) {
    eprintln!("Update failed: {}", msg);
    let restart_app = app.clone();
    let next = if restart {
        "Lute will restart on the current version."
    } else {
        "Lute will try again next time it starts."
    };
    app.dialog()
        .message(format!("{}\n\n{}", msg, next))
        .title("Update failed")
        .kind(MessageDialogKind::Error)
        .show(move |_| {
            if restart {
                restart_app.restart();
            }
        });
}

/// Kill the spawned Lute server, if one is running. Idempotent.
fn kill_server(app: &AppHandle) {
    SERVER_PID.store(0, Ordering::SeqCst);
    if let Some(state) = app.try_state::<ServerProcess>() {
        if let Ok(mut guard) = state.0.lock() {
            if let Some(mut child) = guard.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

fn main() {
    // Safety net: kill the server on any normal process exit, including the
    // macOS app-quit path that bypasses Tauri's exit events.
    #[cfg(unix)]
    unsafe {
        libc::atexit(cleanup_on_exit);
    }

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(ServerProcess(Mutex::new(None)))
        .setup(|app| {
            let handle = app.handle().clone();

            let window = WebviewWindowBuilder::new(
                &handle,
                "main",
                WebviewUrl::App("index.html".into()),
            )
            .title("Lute Fork")
            .inner_size(1200.0, 820.0)
            .min_inner_size(800.0, 600.0)
            .initialization_script(INIT_SCRIPT)
            .build()?;

            // Lute guards its destructive actions with `confirm()`, so without
            // this they silently do nothing on macOS. See `js_dialogs`.
            #[cfg(target_os = "macos")]
            window.with_webview(|webview| js_dialogs::install(webview.inner()))?;

            // Closing the window shuts down the server and quits the app
            // (matters on macOS, where closing a window otherwise keeps the
            // process alive).
            let close_handle = handle.clone();
            window.on_window_event(move |event| {
                if let WindowEvent::CloseRequested { .. } = event {
                    kill_server(&close_handle);
                    close_handle.exit(0);
                }
            });

            tauri::async_runtime::spawn(check_for_update(handle.clone()));

            // Boot the server (or connect to a remote one) off the main thread
            // so the splash window stays responsive.
            let thread_handle = handle.clone();
            let win = window.clone();
            thread::spawn(move || {
                if let Some(url) = remote_url(&thread_handle) {
                    navigate(&win, &url);
                    return;
                }

                let port = free_port();
                let (mut cmd, python) = match server_command(&thread_handle, port) {
                    Ok(c) => c,
                    Err(e) => {
                        show_error(&win, &format!("Could not start the Lute server.\n\n{}", e));
                        return;
                    }
                };

                let spawn_result = cmd.spawn();

                match spawn_result {
                    Ok(child) => {
                        SERVER_PID.store(child.id() as i32, Ordering::SeqCst);
                        let state = thread_handle.state::<ServerProcess>();
                        *state.0.lock().unwrap() = Some(child);
                    }
                    Err(e) => {
                        show_error(
                            &win,
                            &format!(
                                "Could not launch the Lute server with '{}'.\n\n{}\n\n\
                                 Set LUTE_PYTHON to a Python that has Lute installed, \
                                 or create a .venv in the project root.",
                                python, e
                            ),
                        );
                        return;
                    }
                }

                if wait_for_server(port, Duration::from_secs(90)) {
                    navigate(&win, &format!("http://127.0.0.1:{}/", port));
                } else {
                    show_error(
                        &win,
                        &format!(
                            "The Lute server did not become ready in time. {}",
                            log_hint(&thread_handle)
                        ),
                    );
                }
            });

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building the Lute desktop app")
        .run(|app_handle, event| match event {
            RunEvent::ExitRequested { .. } | RunEvent::Exit => kill_server(app_handle),
            _ => {}
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_core_version_from_release_notes() {
        let notes = "Lute Fork 1.1.0\n\nLute core: 3.10.4\n\nChanges: ...";
        assert_eq!(release_core_version(Some(notes)).as_deref(), Some("3.10.4"));
    }

    #[test]
    fn no_core_version_without_the_line() {
        assert_eq!(release_core_version(Some("Just some notes")), None);
        assert_eq!(release_core_version(Some("Lute core:   ")), None);
        assert_eq!(release_core_version(None), None);
    }

    #[test]
    fn build_records_core_version() {
        assert!(LUTE_CORE_VERSION.chars().next().unwrap().is_ascii_digit());
    }
}
