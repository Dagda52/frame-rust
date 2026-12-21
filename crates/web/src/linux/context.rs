//! The `WebKitWebContext` of one wallpaper folder: its own storage, sandboxed web processes.
//!
//! Web wallpapers are untrusted content, so each folder gets a separate data and cache directory
//! and WebKit's bubblewrap sandbox is enabled before the first web process exists.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use gtk::glib;
use gtk::glib::object::ObjectExt;
use webkit2gtk::{
    CacheModel, DownloadExt, WebContext, WebContextExt, WebView, WebViewExt, WebsiteDataManager,
};

/// Returns `base/frame-rust/webview-wallpaper/<id>`, falling back to the temporary directory.
fn storage_dir(base: Option<PathBuf>, id: &str) -> PathBuf {
    base.unwrap_or_else(std::env::temp_dir)
        .join("frame-rust")
        .join("webview-wallpaper")
        .join(id)
}

/// Whether `bwrap` can create the namespaces WebKit's sandbox needs on this system.
///
/// Ubuntu restricts unprivileged user namespaces with AppArmor; enabling the sandbox where it
/// cannot start would leave every wallpaper blank.
fn sandbox_works() -> bool {
    static WORKS: OnceLock<bool> = OnceLock::new();
    *WORKS.get_or_init(|| {
        let bwrap = Command::new("/usr/bin/bwrap")
            .args(["--unshare-user", "--unshare-pid", "--unshare-net"])
            .args(["--ro-bind", "/", "/", "true"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        let works = bwrap && PathBuf::from("/usr/bin/xdg-dbus-proxy").is_file();
        if !works {
            tracing::warn!(
                "the WebKit sandbox cannot start (needs bubblewrap, xdg-dbus-proxy and \
                 unprivileged user namespaces); web wallpapers run unsandboxed"
            );
        }
        works
    })
}

fn new_context(id: &str) -> WebContext {
    let data = storage_dir(frame_scene::linux_paths::data_home(), id);
    let cache = storage_dir(frame_scene::linux_paths::cache_home(), id);
    let manager = WebsiteDataManager::builder()
        .base_data_directory(data.to_string_lossy().as_ref())
        .base_cache_directory(cache.to_string_lossy().as_ref())
        .build();
    let context = WebContext::builder().website_data_manager(&manager).build();
    // Must precede the first web process.
    if sandbox_works() {
        context.set_sandbox_enabled(true);
    }
    // Assets are local; a browser cache would only duplicate them.
    context.set_cache_model(CacheModel::DocumentViewer);
    context.connect_download_started(|_, download| download.cancel());
    context
}

/// Returns a never-loaded web view carrying the context of wallpaper `id`.
///
/// `wry` can only be handed a custom context through a related view. Views of the same folder
/// share one context, and so one storage.
pub(crate) fn seed_view(id: &str) -> WebView {
    thread_local! {
        static SEEDS: RefCell<HashMap<String, glib::WeakRef<WebView>>> = RefCell::default();
    }
    SEEDS.with_borrow_mut(|seeds| {
        if let Some(seed) = seeds.get(id).and_then(glib::WeakRef::upgrade) {
            return seed;
        }
        let seed = WebView::builder().web_context(&new_context(id)).build();
        debug_assert!(seed.context().is_some());
        seeds.insert(id.to_string(), seed.downgrade());
        seed
    })
}
