//! One WebKitGTK web view in its own GTK3 Wayland window: the Linux [`WebWallpaperView`].

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gtk::prelude::*;
use raw_window_handle::HasWindowHandle;
use serde_json::Value;
use webkit2gtk::{
    CacheModel, HardwareAccelerationPolicy, LoadEvent, PermissionRequestExt, SecurityManagerExt,
    SettingsExt, WebContextExt, WebViewExt,
};
use wry::{WebContext, WebView, WebViewBuilder, WebViewBuilderExtUnix, WebViewExtUnix};

use super::{init_gtk, layer, pump_events_for};
use crate::error::{Result, WebError};
use crate::host::{WebIpcMessage, WebWallpaperConfig};
use crate::protocol::{WALLPAPER_PROTOCOL_SCHEME, build_entry_url, serve_local_asset};
use crate::shim::{
    MediaPlaybackState, MediaPropertiesEvent, MediaThumbnailEvent, MediaTimelineEvent,
    build_apply_general_properties_js, build_apply_user_properties_js, build_audio_dispatch_js,
    build_directory_files_js, build_media_properties_js, build_media_thumbnail_js,
    build_preload_shim_js_with_options, build_resolve_random_file_js, build_set_paused_js,
    project_properties_to_js_map,
};

/// How many times a crashed web process is reloaded before the view is left blank.
const MAX_CRASH_RELOADS: u32 = 3;

/// The monitor a Linux web wallpaper window is placed on.
#[derive(Debug, Clone)]
pub struct LinuxMonitorTarget {
    /// Connector name (for example `DP-1`); the GNOME extension reads it from the window title.
    pub connector: String,
    /// Logical (compositor) position of the monitor's top-left corner.
    pub logical_origin: (i32, i32),
    /// `true` places the window with `wlr-layer-shell` instead of as an `xdg_toplevel`.
    pub layer_shell: bool,
}

/// Converts physical pixels to logical window units for a monitor scale factor.
fn logical_extent(physical: u32, dpi_scale: f32) -> i32 {
    ((physical as f32 / dpi_scale.max(0.5)).round() as i32).max(1)
}

/// Maps a monitor-local physical coordinate to what the shim expects: it divides by the page's
/// native `devicePixelRatio` (GTK's integer scale), which differs from the physical scale under
/// fractional scaling.
fn shim_coordinate(physical: i32, physical_extent: u32, css_extent: i32, native_dpr: i32) -> i32 {
    let scaled = i64::from(physical) * i64::from(css_extent) * i64::from(native_dpr);
    let extent = i64::from(physical_extent.max(1));
    ((scaled + extent / 2).div_euclid(extent)) as i32
}

/// Parses one `window.ipc.postMessage` body from the shim.
fn parse_ipc_message(body: &str) -> Vec<WebIpcMessage> {
    let Ok(val) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let text = |key: &str| {
        val.get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    match val.get("type").and_then(Value::as_str) {
        Some("domReady") => {
            let cross_origin = val
                .get("hasCrossOriginIframe")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let mut out = Vec::new();
            if cross_origin {
                out.push(WebIpcMessage::CrossOriginIframe);
            }
            out.push(WebIpcMessage::DomReady);
            out
        }
        Some("crossOriginIframe") => vec![WebIpcMessage::CrossOriginIframe],
        Some("listenerRegistered") => {
            vec![WebIpcMessage::ListenerRegistered { kind: text("kind") }]
        }
        Some("requestRandomFile") => vec![WebIpcMessage::RequestRandomFile {
            id: val.get("id").and_then(Value::as_u64).unwrap_or(0),
            property_name: text("propertyName"),
        }],
        _ => Vec::new(),
    }
}

/// Page storage (`localStorage`, IndexedDB, cookies) must persist, so it lives under the XDG
/// data home. `wry` cannot put WebKit's cache elsewhere; [`harden`] keeps that cache minimal.
fn web_wallpaper_data_dir() -> PathBuf {
    frame_scene::linux_paths::data_home()
        .unwrap_or_else(std::env::temp_dir)
        .join("frame-rust")
        .join("webview-wallpaper")
}

/// Returns whether the top-level page may navigate to `uri`: only the wallpaper's own origin.
fn navigation_allowed(uri: &str, origin: &str) -> bool {
    uri.starts_with(origin) || uri == "about:blank"
}

/// Finds the GDK monitor whose logical origin is `origin`.
fn gdk_monitor_at(origin: (i32, i32)) -> Option<gtk::gdk::Monitor> {
    let display = gtk::gdk::Display::default()?;
    (0..display.n_monitors())
        .filter_map(|i| display.monitor(i))
        .find(|m| (m.geometry().x(), m.geometry().y()) == origin)
}

/// Hosted WebKitGTK view rendering a Wallpaper Engine HTML/JS wallpaper on one monitor.
pub struct WebWallpaperView {
    // Field declaration order matters: drop `webview` before `_web_context` and `window`.
    webview: WebView,
    _web_context: WebContext,
    window: gtk::Window,
    width: u32,
    height: u32,
    dpi_scale: f32,
    paused: bool,
    muted: bool,
    wants_audio: bool,
    wants_media: bool,
    needs_media_resync: bool,
    ipc_inbox: Arc<Mutex<Vec<WebIpcMessage>>>,
    directory_bindings: BTreeMap<String, PathBuf>,
    random_counter: usize,
}

impl WebWallpaperView {
    /// Always fails on Linux: a Wayland surface cannot parent the web view. Use
    /// [`Self::build_for_monitor`].
    pub fn build_for_window<W: HasWindowHandle>(
        parent_window: &W,
        config: WebWallpaperConfig,
    ) -> Result<Self> {
        let _ = (parent_window, config);
        Err(WebError::Unsupported(
            "embedding a web view in another window on Linux",
        ))
    }

    /// Creates the wallpaper window for `target` and loads the wallpaper in it.
    pub fn build_for_monitor(
        target: &LinuxMonitorTarget,
        config: WebWallpaperConfig,
    ) -> Result<Self> {
        let entry_disk = config.root_dir.join(&config.entry_file);
        if !entry_disk.is_file() {
            return Err(WebError::EntryNotFound(entry_disk));
        }
        init_gtk()?;

        let user_props = config
            .project
            .as_ref()
            .map(project_properties_to_js_map)
            .unwrap_or_default();
        let user_json = serde_json::to_string(&Value::Object(user_props))
            .map_err(|e| WebError::Serialization(e.to_string()))?;
        let general_json = serde_json::to_string(&serde_json::json!({
            "fps": config.target_fps,
            "language": config.language,
            "__frameMuted": config.muted,
        }))
        .map_err(|e| WebError::Serialization(e.to_string()))?;
        let preload_js = build_preload_shim_js_with_options(
            &user_json,
            &general_json,
            f32::from(config.render_scale_percent.clamp(50, 100)) / 100.0,
            !config.high_perf_gpu,
        );

        let dpi_scale = config.dpi_scale.max(0.5);
        let window = gtk::Window::new(gtk::WindowType::Toplevel);
        window.set_title(&format!("frame-rust-wallpaper@{}", target.connector));
        window.set_decorated(false);
        window.set_accept_focus(false);
        window.set_focus_on_map(false);
        window.set_default_size(
            logical_extent(config.width, dpi_scale),
            logical_extent(config.height, dpi_scale),
        );
        // The window goes away only with the view.
        window.connect_delete_event(|_, _| gtk::glib::Propagation::Stop);
        if target.layer_shell {
            layer::make_background(&window, gdk_monitor_at(target.logical_origin).as_ref())?;
        }

        let data_dir = web_wallpaper_data_dir();
        if let Err(err) = std::fs::create_dir_all(&data_dir) {
            tracing::warn!(error = %err, dir = %data_dir.display(), "cannot create the web data directory");
        }
        let mut web_context = WebContext::new(Some(data_dir));

        let ipc_inbox: Arc<Mutex<Vec<WebIpcMessage>>> = Arc::default();
        let ipc_sink = Arc::clone(&ipc_inbox);
        let root_for_protocol = config.root_dir.clone();
        let webview = WebViewBuilder::new_with_web_context(&mut web_context)
            .with_background_color((0, 0, 0, 255))
            .with_autoplay(true)
            .with_focused(false)
            .with_devtools(config.devtools)
            .with_initialization_script(&preload_js)
            .with_custom_protocol(WALLPAPER_PROTOCOL_SCHEME.to_string(), move |_id, req| {
                serve_local_asset(&root_for_protocol, &req)
            })
            .with_download_started_handler(|_url, _path| false)
            .with_new_window_req_handler(|_url, _features| wry::NewWindowResponse::Deny)
            .with_ipc_handler(move |req| {
                if let Ok(mut guard) = ipc_sink.lock() {
                    guard.extend(parse_ipc_message(req.body()));
                }
            })
            .build_gtk(&window)
            .map_err(|e| WebError::WebView(e.to_string()))?;

        let entry_url = build_entry_url(&config.entry_file);
        harden(&webview.webview(), &config, build_entry_url(""));
        webview
            .load_url(&entry_url)
            .map_err(|e| WebError::WebView(e.to_string()))?;

        window.show_all();
        // Synthetic events carry the input, so real pointer events pass through to the desktop.
        // With DevTools enabled the view stays clickable, to reach "Inspect Element".
        if !config.devtools {
            window.input_shape_combine_region(Some(&gtk::cairo::Region::create()));
        }
        pump_events_for(Duration::ZERO);

        tracing::info!(
            url = %entry_url,
            connector = %target.connector,
            width = config.width,
            height = config.height,
            "initialized WebKitGTK wallpaper"
        );

        Ok(Self {
            webview,
            _web_context: web_context,
            window,
            width: config.width.max(1),
            height: config.height.max(1),
            dpi_scale,
            paused: false,
            muted: config.muted,
            wants_audio: false,
            wants_media: false,
            needs_media_resync: false,
            ipc_inbox,
            directory_bindings: BTreeMap::new(),
            random_counter: 0,
        })
    }

    /// Resizes the window to the monitor's physical size (at the current DPI scale).
    pub fn resize(&self, width: u32, height: u32) -> Result<()> {
        // The cursor mapping reads the window allocation, so only the size request changes here.
        self.window.resize(
            logical_extent(width, self.dpi_scale),
            logical_extent(height, self.dpi_scale),
        );
        Ok(())
    }

    /// Updates the monitor DPI scale factor after a display scaling change.
    pub fn set_dpi_scale(&mut self, dpi_scale: f32) {
        self.dpi_scale = dpi_scale.max(0.5);
    }

    /// Pauses or resumes the wallpaper through the shim (`setPaused`, `requestAnimationFrame`,
    /// timers, media and CSS animations); the last frame stays on screen.
    pub fn set_paused(&mut self, paused: bool) -> Result<()> {
        if self.paused == paused {
            return Ok(());
        }
        self.eval(&build_set_paused_js(paused))?;
        self.paused = paused;
        if !paused {
            self.needs_media_resync = true;
        }
        Ok(())
    }

    /// Returns whether this web wallpaper is currently paused.
    #[must_use]
    pub const fn is_paused(&self) -> bool {
        self.paused
    }

    /// Returns `true` if the web page called `window.wallpaperRegisterAudioListener`.
    #[must_use]
    pub const fn wants_audio(&self) -> bool {
        self.wants_audio
    }

    /// Returns `true` if the web page called any `window.wallpaperRegisterMedia*Listener`.
    #[must_use]
    pub const fn wants_media(&self) -> bool {
        self.wants_media
    }

    /// Returns `true` once after `DomReady`, late media listener registration, or unpausing.
    pub const fn take_media_resync_needed(&mut self) -> bool {
        let flag = self.needs_media_resync;
        self.needs_media_resync = false;
        flag
    }

    /// Mutes or unmutes the whole view (`WebKitWebView:is-muted`) and the page's media.
    pub fn set_muted(&mut self, muted: bool) {
        if self.muted == muted {
            return;
        }
        self.muted = muted;
        self.webview.webview().set_is_muted(muted);
        let _ = self.eval(&format!(
            "window.__frameBridge && window.__frameBridge.setMuted({muted});"
        ));
    }

    /// Binds a local folder to a `directory` user property (`ondemand` / `fetchall`).
    pub fn bind_directory_property(&mut self, property_name: impl Into<String>, dir: PathBuf) {
        self.directory_bindings.insert(property_name.into(), dir);
    }

    /// Drains queued IPC messages (answering `requestRandomFile`) and returns them.
    pub fn pump_ipc(&mut self) -> Vec<WebIpcMessage> {
        pump_events_for(Duration::ZERO);
        let messages = {
            let Ok(mut guard) = self.ipc_inbox.lock() else {
                return Vec::new();
            };
            std::mem::take(&mut *guard)
        };
        for msg in &messages {
            match msg {
                WebIpcMessage::DomReady => self.needs_media_resync = true,
                WebIpcMessage::CrossOriginIframe => {}
                WebIpcMessage::ListenerRegistered { kind } => match kind.as_str() {
                    "audio" => self.wants_audio = true,
                    "media" => {
                        self.wants_media = true;
                        self.needs_media_resync = true;
                    }
                    _ => {}
                },
                WebIpcMessage::RequestRandomFile { id, property_name } => {
                    let picked = self.pick_random_file(property_name).unwrap_or_default();
                    if let Ok(js) = build_resolve_random_file_js(*id, property_name, &picked) {
                        let _ = self.eval(&js);
                    }
                }
            }
        }
        messages
    }

    fn pick_random_file(&mut self, property_name: &str) -> Option<String> {
        let dir = self.directory_bindings.get(property_name)?;
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .ok()?
            .filter_map(|e| e.ok().map(|entry| entry.path()))
            .filter(|p| p.is_file())
            .collect();
        files.sort();
        if files.is_empty() {
            return None;
        }
        let idx = self.random_counter % files.len();
        self.random_counter = self.random_counter.wrapping_add(1);
        Some(files[idx].to_string_lossy().into_owned())
    }

    fn eval(&self, js: &str) -> Result<()> {
        self.webview
            .evaluate_script(js)
            .map_err(|e| WebError::WebView(e.to_string()))
    }

    /// Sends updated user properties to `applyUserProperties`.
    pub fn apply_user_properties(&self, props: &BTreeMap<String, Value>) -> Result<()> {
        self.eval(&build_apply_user_properties_js(props)?)
    }

    /// Sends general settings (`fps`, `language`) to `applyGeneralProperties`.
    pub fn apply_general_properties(&self, fps: u32, language: &str) -> Result<()> {
        self.eval(&build_apply_general_properties_js(fps, language)?)
    }

    /// Pushes a 128-element stereo audio spectrum to registered listeners.
    pub fn push_audio_spectrum(&self, samples: &[f32; 128]) -> Result<()> {
        self.eval(&build_audio_dispatch_js(samples))
    }

    /// Notifies `wallpaperRegisterMediaStatusListener`.
    pub fn push_media_status(&self, enabled: bool) -> Result<()> {
        self.eval(&format!(
            "window.__frameBridge && window.__frameBridge.dispatchMediaStatus({enabled});"
        ))
    }

    /// Notifies `wallpaperRegisterMediaPropertiesListener`.
    pub fn push_media_properties(&self, ev: &MediaPropertiesEvent) -> Result<()> {
        self.eval(&build_media_properties_js(ev)?)
    }

    /// Notifies `wallpaperRegisterMediaPlaybackListener`.
    pub fn push_media_playback(&self, state: MediaPlaybackState) -> Result<()> {
        self.eval(&format!(
            "window.__frameBridge && window.__frameBridge.dispatchMediaPlayback({});",
            state as u8
        ))
    }

    /// Notifies `wallpaperRegisterMediaTimelineListener`.
    pub fn push_media_timeline(&self, ev: MediaTimelineEvent) -> Result<()> {
        let finite = |v: f64| if v.is_finite() { v.max(0.0) } else { 0.0 };
        let (pos, dur) = (finite(ev.position), finite(ev.duration));
        self.eval(&format!(
            "window.__frameBridge && window.__frameBridge.dispatchMediaTimeline({pos:.3}, {dur:.3});"
        ))
    }

    /// Notifies `wallpaperRegisterMediaThumbnailListener`.
    pub fn push_media_thumbnail(&self, ev: &MediaThumbnailEvent) -> Result<()> {
        self.eval(&build_media_thumbnail_js(ev)?)
    }

    /// Notifies `userDirectoryFilesAddedOrChanged` or `userDirectoryFilesRemoved`.
    pub fn notify_directory_files(
        &self,
        property_name: &str,
        files: &[String],
        removed: bool,
    ) -> Result<()> {
        self.eval(&build_directory_files_js(property_name, files, removed)?)
    }

    /// Forwards a monitor-local mouse move (physical pixels) as synthetic DOM events.
    pub fn forward_mouse_move(&self, local_x: i32, local_y: i32) -> Result<()> {
        self.forward_mouse_move_with_buttons(local_x, local_y, 0)
    }

    /// Forwards a mouse move with button state (`1` = primary button held).
    pub fn forward_mouse_move_with_buttons(
        &self,
        local_x: i32,
        local_y: i32,
        buttons: u8,
    ) -> Result<()> {
        let (x, y) = self.shim_position(local_x, local_y);
        self.eval(&format!(
            "window.__frameBridge && window.__frameBridge.dispatchMouseMove({x}, {y}, {buttons});"
        ))
    }

    /// Forwards a primary button press or release (plus `click` on release).
    pub fn forward_mouse_button(&self, local_x: i32, local_y: i32, is_down: bool) -> Result<()> {
        let (x, y) = self.shim_position(local_x, local_y);
        self.eval(&format!(
            "window.__frameBridge && window.__frameBridge.dispatchMouseButton({x}, {y}, {is_down});"
        ))
    }

    fn shim_position(&self, local_x: i32, local_y: i32) -> (i32, i32) {
        let dpr = self.window.scale_factor();
        let allocation = self.window.allocation();
        (
            shim_coordinate(local_x, self.width, allocation.width(), dpr),
            shim_coordinate(local_y, self.height, allocation.height(), dpr),
        )
    }
}

impl Drop for WebWallpaperView {
    /// Stops the web process's page and destroys the window.
    fn drop(&mut self) {
        let view = self.webview.webview();
        view.stop_loading();
        view.terminate_web_process();
        // SAFETY: `self.window` is owned by this view and never used after this point; the web
        // view it contains is kept alive by `self.webview`'s own reference.
        unsafe { self.window.destroy() };
        pump_events_for(Duration::ZERO);
    }
}

/// Applies the wallpaper security policy and rendering settings to a new web view.
fn harden(view: &webkit2gtk::WebView, config: &WebWallpaperConfig, origin: String) {
    if let Some(context) = view.context() {
        // Assets are local files; a browser cache would only duplicate them.
        context.set_cache_model(CacheModel::DocumentViewer);
        if let Some(security) = context.security_manager() {
            security.register_uri_scheme_as_cors_enabled(WALLPAPER_PROTOCOL_SCHEME);
        }
    }
    if let Some(settings) = WebViewExt::settings(view) {
        settings.set_allow_file_access_from_file_urls(false);
        settings.set_allow_universal_access_from_file_urls(false);
        settings.set_javascript_can_open_windows_automatically(false);
        settings.set_media_playback_requires_user_gesture(false);
        // `--devtools` also mirrors the page console to stdout.
        settings.set_enable_write_console_messages_to_stdout(config.devtools);
        if config.high_perf_gpu {
            settings.set_hardware_acceleration_policy(HardwareAccelerationPolicy::Always);
        }
    }
    view.set_is_muted(config.muted);
    view.connect_permission_request(|_, request| {
        request.deny();
        true
    });
    view.connect_script_dialog(|_, _| true);
    if !config.devtools {
        view.connect_context_menu(|_, _, _, _| true);
    }
    // `load-changed` reports the top-level page only, so iframes stay free to load.
    view.connect_load_changed(move |view, event| {
        if matches!(event, LoadEvent::Started | LoadEvent::Redirected)
            && let Some(uri) = view.uri()
            && !navigation_allowed(&uri, &origin)
        {
            tracing::warn!(uri = %uri, "blocked wallpaper navigation");
            view.stop_loading();
        }
    });
    let crashes = Rc::new(Cell::new(0u32));
    view.connect_web_process_terminated(move |view, reason| {
        use webkit2gtk::WebProcessTerminationReason as Reason;
        if reason != Reason::TerminatedByApi && crashes.get() < MAX_CRASH_RELOADS {
            crashes.set(crashes.get() + 1);
            tracing::warn!(?reason, "web process ended; reloading the wallpaper");
            view.reload();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logical_extent_divides_by_the_scale() {
        assert_eq!(logical_extent(1920, 1.0), 1920);
        assert_eq!(logical_extent(2880, 1.5), 1920);
        assert_eq!(logical_extent(0, 2.0), 1);
    }

    #[test]
    fn shim_coordinates_undo_gtk_integer_scaling() {
        // 100%: unchanged.
        assert_eq!(shim_coordinate(960, 1920, 1920, 1), 960);
        // 150% on 2880 px: 1920 logical, GTK scale 2; the shim divides by 2 -> 960 CSS px.
        assert_eq!(shim_coordinate(1440, 2880, 1920, 2), 1920);
    }

    #[test]
    fn only_the_wallpaper_origin_may_be_navigated_to() {
        let origin = "frame://localhost/";
        assert!(navigation_allowed("frame://localhost/a/b.html", origin));
        assert!(navigation_allowed("about:blank", origin));
        assert!(!navigation_allowed("https://example.com/", origin));
        assert!(!navigation_allowed("file:///etc/passwd", origin));
        assert!(!navigation_allowed("frame://localhost.evil/", origin));
    }

    #[test]
    fn parses_shim_ipc_messages() {
        let ready = parse_ipc_message(r#"{"type":"domReady","hasCrossOriginIframe":true}"#);
        assert!(matches!(
            ready[..],
            [WebIpcMessage::CrossOriginIframe, WebIpcMessage::DomReady]
        ));
        let random =
            parse_ipc_message(r#"{"type":"requestRandomFile","id":3,"propertyName":"dir"}"#);
        assert!(matches!(
            &random[..],
            [WebIpcMessage::RequestRandomFile { id: 3, property_name }] if property_name == "dir"
        ));
        assert!(parse_ipc_message("not json").is_empty());
        assert!(parse_ipc_message(r#"{"type":"other"}"#).is_empty());
    }
}
