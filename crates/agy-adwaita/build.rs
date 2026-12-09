use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn emit_rerun_recursive(dir: &Path) {
    println!("cargo:rerun-if-changed={}", dir.display());
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            emit_rerun_recursive(&path);
        } else {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let icons_dir = manifest_dir.join("data/icons");
    let xml_path = icons_dir.join("resources.gresource.xml");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let target = out_dir.join("agy-adwaita.gresource");

    println!("cargo:rerun-if-changed={}", xml_path.display());
    emit_rerun_recursive(&icons_dir.join("hicolor"));

    let status = Command::new("glib-compile-resources")
        .arg("--sourcedir")
        .arg(&icons_dir)
        .arg("--target")
        .arg(&target)
        .arg(&xml_path)
        .status()
        .expect("Failed to execute `glib-compile-resources` (install glib2-devel)");

    assert!(
        status.success(),
        "`glib-compile-resources` failed with status {status}"
    );
}
