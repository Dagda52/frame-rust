//! Linux end-to-end checks for `frame-ui` content modules: installs land in the folders the
//! library scanner reads.
#![cfg(target_os = "linux")]

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;

use frame_ui::archive::extract_wallpaper_archive;
use frame_ui::catalog::{catalog_install_root, install_catalog_wallpaper, list_free_catalog};
use frame_ui::sources::external_downloads_dir;
use zip::write::SimpleFileOptions;

/// Fresh scratch directory under the system temp dir.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("frame-ui-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Re-runs the ignored test `name` of this binary with private XDG directories, because the
/// environment cannot be changed safely inside a multi-threaded test process.
fn run_isolated(name: &str) {
    let root = scratch(name);
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--ignored", "--nocapture"])
        .env("HOME", &root)
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_CACHE_HOME", root.join("cache"))
        .status()
        .unwrap();
    assert!(status.success());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn installs_and_imports_are_found_by_the_library_scanner() {
    run_isolated("isolated_install_and_scan");
}

#[test]
#[ignore = "helper: needs the private XDG environment set by its parent test"]
fn isolated_install_and_scan() {
    let data = PathBuf::from(std::env::var_os("XDG_DATA_HOME").unwrap());
    assert_eq!(catalog_install_root(), data.join("frame-rust/catalog"));
    assert_eq!(external_downloads_dir(), data.join("frame-rust/downloads"));

    let id = list_free_catalog(&BTreeSet::new())[0].id.clone();
    let (installed, _) = install_catalog_wallpaper(&id).unwrap();

    let zip_path = data.join("Clip Pack.zip");
    let mut zip = zip::ZipWriter::new(File::create(&zip_path).unwrap());
    zip.start_file("clip.gif", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"GIF89a").unwrap();
    zip.finish().unwrap();
    let imported = extract_wallpaper_archive(&zip_path).unwrap().wallpaper_dir;

    let scan = frame_scene::scan_wallpaper_library(&[], None);
    for dir in [&installed, &imported] {
        let canonical = fs::canonicalize(dir).unwrap();
        assert!(
            scan.entries
                .iter()
                .any(|e| fs::canonicalize(&e.dir).is_ok_and(|d| d == canonical)),
            "{} not scanned (roots {:?})",
            dir.display(),
            scan.scanned_roots
        );
    }
}
