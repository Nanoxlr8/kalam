//! Packs the files of `ui/` into the program, and gives the exe its icon, version and manifest.
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::{env, fs};

fn main() {
    let here = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("set by cargo"));
    let root = here.join("../..");
    fs::write(out.join("ui_files.rs"), ui_files(&root.join("ui"))).expect("write the list of ui files");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        resources(&here, &root.join("assets/kalam.ico"));
    }
}

/// A table of (name, bytes). The demo data for browsers stays out.
fn ui_files(folder: &Path) -> String {
    println!("cargo::rerun-if-changed={}", folder.display());
    let mut files: Vec<PathBuf> = fs::read_dir(folder)
        .map(|entries| entries.flatten().map(|entry| entry.path()).filter(|path| path.is_file()).collect())
        .unwrap_or_default();
    files.sort();
    let mut table = String::from("&[\n");
    for path in files {
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default().to_string();
        if name != "mock.js" {
            println!("cargo::rerun-if-changed={}", path.display());
            let path = path.canonicalize().expect("the file exists");
            writeln!(table, "    ({name:?}, include_bytes!({path:?})),").expect("writing to a string");
        }
    }
    table + "]\n"
}

fn resources(here: &Path, icon: &Path) {
    let mut resource = winresource::WindowsResource::new();
    println!("cargo::rerun-if-changed={}", icon.display());
    println!("cargo::rerun-if-changed={}", here.join("kalam.manifest").display());
    if icon.exists() {
        resource.set_icon_with_id(&icon.to_string_lossy(), "1");
    }
    resource.set_manifest_file(&here.join("kalam.manifest").to_string_lossy());
    resource.set("ProductName", "Kalam").set("FileDescription", "Kalam").set("OriginalFilename", "Kalam.exe");
    if let Err(error) = resource.compile() {
        println!("cargo::error=the icon and manifest could not be added: {error}");
    }
}
