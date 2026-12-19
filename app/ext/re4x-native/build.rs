//! Exposes the app version (app/nsh.json `version`) to the native crate,
//! so the About dialog and `xtask` read one single source of truth.
use std::{env, fs, path::Path};

fn main() {
    println!("cargo:rerun-if-changed=../../nsh.json");
    let manifest = env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let nsh_json = Path::new(&manifest).join("../../nsh.json");
    let text = fs::read_to_string(&nsh_json).expect("read app/nsh.json");
    let version = extract_version(&text).unwrap_or_else(|| "0.0.0".to_owned());
    println!("cargo:rustc-env=RE4X_VERSION={version}");
}

/// Minimal, dependency-free read of the top-level `"version": "…"` string.
fn extract_version(json: &str) -> Option<String> {
    let at = json.find("\"version\"")?;
    let rest = &json[at + "\"version\"".len()..];
    let colon = rest.find(':')?;
    let after = rest[colon + 1..].trim_start();
    let after = after.strip_prefix('"')?;
    let end = after.find('"')?;
    Some(after[..end].to_owned())
}
