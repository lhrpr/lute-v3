fn main() {
    // Record which core Lute this build contains (upstream's version, from
    // lute/__init__.py), so the update dialog can say whether an update
    // brings a new core Lute or only fork changes.
    let init = "../../lute/__init__.py";
    println!("cargo:rerun-if-changed={}", init);
    let core = std::fs::read_to_string(init)
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("__version__ = ").map(|v| v.trim().trim_matches('"').to_string()))
        })
        .unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=LUTE_CORE_VERSION={}", core);

    tauri_build::build();
}
