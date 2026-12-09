use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let icons_dir = manifest_dir.join("data/icons");
    let xml_path = icons_dir.join("resources.gresource.xml");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let target = out_dir.join("agy-adwaita.gresource");

    println!("cargo:rerun-if-changed={}", xml_path.display());
    println!(
        "cargo:rerun-if-changed={}",
        icons_dir.join("hicolor").display()
    );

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
