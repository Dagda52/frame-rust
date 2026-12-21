//! Custom `https://frameui.localhost/` (Linux: `frameui://localhost/`) protocol serving embedded UI assets and
//! allow-listed local wallpaper preview images (`preview.gif`, `preview.jpg`, `preview.png`).

use std::borrow::Cow;
#[cfg(target_os = "linux")]
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::fs;
use std::io::Cursor;
#[cfg(windows)]
use std::mem::size_of;
#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageReader, Rgb, RgbImage};
#[cfg(windows)]
use windows::Win32::Foundation::SIZE;
#[cfg(windows)]
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetObjectW, HBITMAP, HDC, HGDIOBJ,
};
#[cfg(windows)]
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMFAttributes, IMFSourceReader, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE,
    MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_VERSION, MFCreateAttributes, MFCreateMediaType,
    MFCreateSourceReaderFromURL, MFMediaType_Video, MFSTARTUP_LITE, MFShutdown, MFStartup,
    MFVideoFormat_RGB32,
};
#[cfg(windows)]
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
#[cfg(windows)]
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
#[cfg(windows)]
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_THUMBNAILONLY,
};
#[cfg(windows)]
use windows::core::{GUID, Interface, PCWSTR};
use wry::http::{Request, Response, StatusCode, header};

/// Returns `true` when `url` is a page of the embedded UI, the only origin allowed to send
/// IPC requests or be navigated to. The trailing slash is part of the comparison, so
/// `frameui://localhost.example/` does not pass.
#[cfg(target_os = "linux")]
#[must_use]
pub fn is_trusted_ui_url(url: &str) -> bool {
    url.strip_prefix(UI_ORIGIN)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// Custom scheme registered with `wry` (`https://frameui.localhost/`).
pub const UI_PROTOCOL_SCHEME: &str = "frameui";

/// Origin of every UI asset and preview URL, in the form WebView2 exposes custom schemes.
#[cfg(windows)]
pub const UI_ORIGIN: &str = "https://frameui.localhost";

/// Origin of every UI asset and preview URL, in the form WebKitGTK exposes custom schemes.
#[cfg(target_os = "linux")]
pub const UI_ORIGIN: &str = "frameui://localhost";

/// Root URL loaded by the desktop UI WebView2 instance.
#[cfg(windows)]
pub const UI_ENTRY_URL: &str = "https://frameui.localhost/index.html";

/// Root URL loaded by the desktop UI WebKitGTK instance.
#[cfg(target_os = "linux")]
pub const UI_ENTRY_URL: &str = "frameui://localhost/index.html";

const INDEX_HTML: &str = include_str!("../assets/index.html");
const STYLES_CSS: &str = include_str!("../assets/styles.css");
const APP_JS: &str = include_str!("../assets/app.js");
const YOUTUBE_JS: &str = include_str!("../assets/youtube.js");

/// Embedded Simplified Chinese translation catalog (served only when `zh-CN` is selected).
pub const ZH_CN_JSON: &str = include_str!("../assets/i18n/zh-CN.json");

/// Embedded Turkish translation catalog (served only when `tr` is selected).
pub const TR_JSON: &str = include_str!("../assets/i18n/tr.json");

/// Embedded `frame-rust` application logo PNG (used in the UI header and taskbar).
pub const APP_LOGO_PNG: &[u8] = include_bytes!("../assets/logo.png");

/// Embedded cropped bold copper-`F` icon PNG for the 16x16 Windows system tray notification area.
pub const TRAY_LOGO_PNG: &[u8] = include_bytes!("../assets/tray.png");

/// Thread-safe allow-list mapping wallpaper preview IDs to validated on-disk image paths.
///
/// Serving previews strictly through this ID lookup table eliminates arbitrary filesystem read
/// or path traversal risks from WebView requests.
#[derive(Debug, Clone, Default)]
pub struct PreviewRegistry {
    map: Arc<RwLock<HashMap<String, PathBuf>>>,
}

impl PreviewRegistry {
    /// Replaces the registry with the latest scanned `(id -> preview_path)` mapping.
    pub fn replace_all(&self, entries: HashMap<String, PathBuf>) {
        if let Ok(mut guard) = self.map.write() {
            *guard = entries;
        }
    }

    /// Resolves a registered preview path by wallpaper key.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<PathBuf> {
        self.map.read().ok()?.get(key).cloned()
    }
}

/// Handles a WebView2 custom-protocol request for `https://frameui.localhost/...`.
pub fn serve_ui_request(
    previews: &PreviewRegistry,
    language: &str,
    request: &Request<Vec<u8>>,
) -> Response<Cow<'static, [u8]>> {
    let raw_path = request.uri().path();
    let trimmed = raw_path.trim_start_matches('/');

    match trimmed {
        "" | "index.html" => text_response(StatusCode::OK, "text/html; charset=utf-8", INDEX_HTML),
        "styles.css" => text_response(StatusCode::OK, "text/css; charset=utf-8", STYLES_CSS),
        "app.js" => text_response(
            StatusCode::OK,
            "application/javascript; charset=utf-8",
            APP_JS,
        ),
        "youtube.js" => text_response(
            StatusCode::OK,
            "application/javascript; charset=utf-8",
            YOUTUBE_JS,
        ),
        "i18n/zh-CN.json" if language == "zh-CN" => text_response(
            StatusCode::OK,
            "application/json; charset=utf-8",
            ZH_CN_JSON,
        ),
        "i18n/tr.json" if language == "tr" => {
            text_response(StatusCode::OK, "application/json; charset=utf-8", TR_JSON)
        }
        "logo.png" => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "image/png")
            .header(header::CACHE_CONTROL, "public, max-age=86400")
            .body(Cow::Borrowed(APP_LOGO_PNG))
            .unwrap_or_else(|_| Response::new(Cow::Borrowed(b"".as_slice()))),
        other => {
            if let Some(encoded_key) = other.strip_prefix("preview/") {
                serve_preview(previews, encoded_key, request.uri().query())
            } else {
                not_found("Resource not found")
            }
        }
    }
}

/// Directory storing on-disk static JPEG grid thumbnails (`%LOCALAPPDATA%\frame-rust\thumbs`).
#[cfg(windows)]
fn thumbnail_cache_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("frame-rust").join("thumbs")
}

/// Directory storing on-disk static JPEG grid thumbnails (`%LOCALAPPDATA%\frame-rust\thumbs`).
///
/// Linux sibling: the XDG base directory.
#[cfg(target_os = "linux")]
fn thumbnail_cache_dir() -> PathBuf {
    let base = frame_scene::linux_paths::cache_home().unwrap_or_else(std::env::temp_dir);
    base.join("frame-rust").join("thumbs")
}

/// Computes a compact `<len>_<mtime_secs>` fingerprint for an on-disk preview image.
fn file_stamp(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    Some(format!("{}_{}", meta.len(), mtime))
}

/// Returns `true` when `path` is a local video file whose cover thumbnail should be extracted
/// as a static JPEG frame rather than decoded with an image reader.
#[must_use]
pub fn is_video_preview_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" | "wmv"
            )
        })
}

/// RAII guard for per-call COM initialization on the protocol handler thread.
#[cfg(windows)]
struct ComInitGuard {
    initialized: bool,
}

#[cfg(windows)]
impl ComInitGuard {
    fn init() -> Self {
        // SAFETY: `CoInitializeEx` is safe to call on any thread; `RPC_E_CHANGED_MODE` returns
        // an error and is intentionally treated as already-initialized on the caller's apartment.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self {
            initialized: hr.is_ok(),
        }
    }
}

#[cfg(windows)]
impl Drop for ComInitGuard {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: Paired with a successful `CoInitializeEx` on this thread.
            unsafe {
                CoUninitialize();
            }
        }
    }
}

/// RAII guard ensuring a GDI `HBITMAP` is released with `DeleteObject`.
#[cfg(windows)]
struct OwnedBitmap(HBITMAP);

#[cfg(windows)]
impl Drop for OwnedBitmap {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` is an exclusively owned GDI bitmap returned by `IShellItemImageFactory`.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0.0));
            }
        }
    }
}

#[cfg(windows)]
/// RAII guard ensuring a memory `HDC` is released with `DeleteDC`.
struct OwnedDc(HDC);

#[cfg(windows)]
impl Drop for OwnedDc {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` was created by `CreateCompatibleDC` and is exclusively owned here.
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

/// RAII guard pairing `MFStartup` with `MFShutdown`.
#[cfg(windows)]
struct MfInitGuard;

#[cfg(windows)]
impl MfInitGuard {
    fn start() -> Option<Self> {
        // SAFETY: `MFStartup(MF_VERSION, MFSTARTUP_LITE)` initializes Media Foundation ref-counted.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }
            .ok()
            .map(|()| Self)
    }
}

#[cfg(windows)]
impl Drop for MfInitGuard {
    fn drop(&mut self) {
        // SAFETY: Paired with a successful `MFStartup` above.
        unsafe {
            let _ = MFShutdown();
        }
    }
}

#[cfg(windows)]
fn to_wide_null(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

#[cfg(windows)]
/// Extracts a video cover frame via Windows Shell (`IShellItemImageFactory::GetImage`),
/// leveraging OS codecs and Explorer's thumbnail pipeline with zero external DLLs.
fn extract_video_frame_shell(path: &Path) -> Option<RgbImage> {
    let _com = ComInitGuard::init();
    let wide = to_wide_null(path);
    // SAFETY: `wide` is NUL-terminated UTF-16 and COM is initialized for this call.
    let factory: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) }.ok()?;
    // Strictly require an actual decoded video thumbnail (never fall back to a generic media icon).
    // SAFETY: `factory` is a valid COM `IShellItemImageFactory`.
    let raw_hbm = unsafe {
        factory.GetImage(
            SIZE { cx: 640, cy: 360 },
            SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK,
        )
    }
    .ok()?;
    let hbm = OwnedBitmap(raw_hbm);

    let mut bmp = BITMAP::default();
    // SAFETY: `hbm.0` is a valid `HBITMAP` and `bmp` has exact `BITMAP` size.
    let got = unsafe {
        GetObjectW(
            HGDIOBJ(hbm.0.0),
            size_of::<BITMAP>() as i32,
            Some(std::ptr::from_mut(&mut bmp).cast()),
        )
    };
    if got <= 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 {
        return None;
    }
    let w = (bmp.bmWidth as u32).min(1920);
    let h = (bmp.bmHeight as u32).min(1080);

    // SAFETY: Creating a temporary memory DC compatible with the screen for `GetDIBits`.
    let hdc = OwnedDc(unsafe { CreateCompatibleDC(None) });
    if hdc.0.is_invalid() {
        return None;
    }

    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32), // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
    // SAFETY: `bgra` is sized to `w * h * 4` matching `bmiHeader` (`32bpp BI_RGB`), and `hdc`/`hbm` are valid.
    let lines = unsafe {
        GetDIBits(
            hdc.0,
            hbm.0,
            0,
            h,
            Some(bgra.as_mut_ptr().cast()),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    if lines <= 0 {
        return None;
    }

    let mut rgb = RgbImage::new(w, h);
    let dst = rgb.as_mut();
    for (sp, dp) in bgra
        .as_chunks::<4>()
        .0
        .iter()
        .zip(dst.as_chunks_mut::<3>().0.iter_mut())
    {
        dp[0] = sp[2];
        dp[1] = sp[1];
        dp[2] = sp[0];
    }
    Some(rgb)
}

#[cfg(windows)]
/// Fallback native video cover frame extractor via Windows Media Foundation (`IMFSourceReader`),
/// ensuring local `.mp4`/`.mov`/`.wmv` covers still generate even when Explorer thumbnails are
/// disabled or when open-GOP MP4s have an empty `stss` sync-sample table (`stss count=0`).
fn extract_video_frame_mf(path: &Path) -> Option<RgbImage> {
    // Try seeking to 1.0s first so videos that fade in from black show a recognizable cover frame;
    // if the file lacks a seekable keyframe table (`stss count=0`) or is shorter than 1s, open a
    // clean reader starting directly at frame 0 with no seek.
    extract_video_frame_mf_at(path, Some(10_000_000))
        .or_else(|| extract_video_frame_mf_at(path, None))
}

#[cfg(windows)]
fn extract_video_frame_mf_at(path: &Path, seek_hns: Option<i64>) -> Option<RgbImage> {
    let _com = ComInitGuard::init();
    let _mf = MfInitGuard::start()?;

    let mut attrs: Option<IMFAttributes> = None;
    // SAFETY: Allocates an `IMFAttributes` container for source reader flags.
    unsafe { MFCreateAttributes(&mut attrs, 1) }.ok()?;
    let attrs = attrs?;
    // SAFETY: Enables YUV/NV12 -> RGB32 video conversion in Media Foundation.
    unsafe { attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1) }.ok()?;

    let wide = to_wide_null(path);
    // SAFETY: `wide` is NUL-terminated UTF-16 and `attrs` is a valid `IMFAttributes`.
    let reader: IMFSourceReader =
        unsafe { MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), &attrs) }.ok()?;

    let stream_idx = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    // SAFETY: Allocates an uncompressed RGB32 output media type.
    let out_type = unsafe { MFCreateMediaType() }.ok()?;
    // SAFETY: Configures RGB32 output format on `reader`.
    unsafe {
        out_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .and_then(|()| out_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32))
            .and_then(|()| reader.SetCurrentMediaType(stream_idx, None, &out_type))
    }
    .ok()?;

    // SAFETY: Queries negotiated frame size and stride from the configured video stream.
    let cur_type = unsafe { reader.GetCurrentMediaType(stream_idx) }.ok()?;
    // SAFETY: `cur_type` is a valid `IMFMediaType`.
    let packed_size = unsafe { cur_type.GetUINT64(&MF_MT_FRAME_SIZE) }.ok()?;
    let mut width = ((packed_size >> 32) as u32).clamp(1, 4096);
    let mut height = ((packed_size & 0xFFFF_FFFF) as u32).clamp(1, 4096);
    // SAFETY: `cur_type` is a valid `IMFMediaType`.
    let mut stride = unsafe { cur_type.GetUINT32(&MF_MT_DEFAULT_STRIDE) }
        .map(|v| v as i32)
        .unwrap_or((width * 4) as i32);

    if let Some(pos_hns) = seek_hns {
        let pos = PROPVARIANT::from(pos_hns);
        let guid_null = GUID::zeroed();
        // SAFETY: Best-effort seek on initialized `IMFSourceReader`.
        if unsafe { reader.SetCurrentPosition(&guid_null, &pos) }.is_err() {
            return None;
        }
    }

    // Allow up to 64 read steps so High-Profile B-frame buffering, `CURRENTMEDIATYPECHANGED`,
    // and stream ticks reliably yield their first decoded frame.
    for _ in 0..64 {
        let mut flags: u32 = 0;
        let mut sample = None;
        // SAFETY: Synchronous read of one decoded video frame from `reader`.
        if unsafe {
            reader.ReadSample(
                stream_idx,
                0,
                None,
                Some(&mut flags),
                None,
                Some(&mut sample),
            )
        }
        .is_err()
        {
            return None;
        }
        if (flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32) != 0 {
            // SAFETY: Re-queries media type if decoder updated dimensions/alignment on first sample.
            if let Ok(nt) = unsafe { reader.GetCurrentMediaType(stream_idx) } {
                // SAFETY: `nt` is a valid `IMFMediaType` returned by `GetCurrentMediaType`.
                if let Ok(ps) = unsafe { nt.GetUINT64(&MF_MT_FRAME_SIZE) } {
                    let nw = (ps >> 32) as u32;
                    let nh = (ps & 0xFFFF_FFFF) as u32;
                    if nw > 0 && nh > 0 {
                        width = nw.clamp(1, 4096);
                        height = nh.clamp(1, 4096);
                    }
                }
                // SAFETY: `nt` is a valid `IMFMediaType` returned by `GetCurrentMediaType`.
                if let Ok(ns) = unsafe { nt.GetUINT32(&MF_MT_DEFAULT_STRIDE) } {
                    stride = ns as i32;
                }
            }
        }
        if (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
            return None;
        }
        let Some(sample) = sample else {
            continue;
        };

        let mut rgb = RgbImage::new(width, height);
        let row_bytes = (width as usize) * 4;
        // SAFETY: `sample` is a valid COM `IMFSample` returned by `ReadSample`.
        if let Ok(raw_buf) = unsafe { sample.GetBufferByIndex(0) }
            && let Ok(buf2d) = raw_buf.cast::<IMF2DBuffer>()
        {
            let mut scanline0: *mut u8 = std::ptr::null_mut();
            let mut pitch: i32 = 0;
            // SAFETY: Locks 2D video buffer for read-only pixel extraction; paired with `Unlock2D`.
            if unsafe { buf2d.Lock2D(&mut scanline0, &mut pitch) }.is_ok() && !scanline0.is_null() {
                let copy_bytes = row_bytes.min(pitch.unsigned_abs().max(row_bytes as u32) as usize);
                let dst_stride = (width as usize) * 3;
                let dst_all = rgb.as_mut();
                for y in 0..(height as usize) {
                    // SAFETY: `scanline0` + `y * pitch` addresses row `y` within the locked 2D surface.
                    let row_ptr = unsafe { scanline0.offset((y as isize) * (pitch as isize)) };
                    // SAFETY: Locked row contains at least `copy_bytes` readable bytes.
                    let src_row = unsafe { std::slice::from_raw_parts(row_ptr, copy_bytes) };
                    let dst_row = &mut dst_all[y * dst_stride..(y + 1) * dst_stride];
                    for (sp, dp) in src_row
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .zip(dst_row.as_chunks_mut::<3>().0.iter_mut())
                    {
                        dp[0] = sp[2];
                        dp[1] = sp[1];
                        dp[2] = sp[0];
                    }
                }
                // SAFETY: Paired with `Lock2D` above.
                unsafe {
                    let _ = buf2d.Unlock2D();
                }
                return Some(rgb);
            }
        }

        // SAFETY: Flattens decoded sample into a contiguous buffer for lock/copy.
        let buf = unsafe { sample.ConvertToContiguousBuffer() }.ok()?;
        let mut ptr: *mut u8 = std::ptr::null_mut();
        let mut cur_len: u32 = 0;
        // SAFETY: Locks contiguous buffer; paired with `Unlock`.
        if unsafe { buf.Lock(&mut ptr, None, Some(&mut cur_len)) }.is_err() || ptr.is_null() {
            return None;
        }
        // SAFETY: `ptr` is valid for `cur_len` bytes until `Unlock`.
        let src = unsafe { std::slice::from_raw_parts(ptr, cur_len as usize) };
        let abs_stride = stride.unsigned_abs().max(row_bytes as u32) as usize;
        let bottom_up = stride < 0;
        let h = height as usize;
        let dst_stride = (width as usize) * 3;
        let dst_all = rgb.as_mut();
        for y in 0..h {
            let src_y = if bottom_up { h - 1 - y } else { y };
            let src_off = src_y.saturating_mul(abs_stride);
            if src_off + row_bytes > src.len() {
                continue;
            }
            let src_row = &src[src_off..src_off + row_bytes];
            let dst_row = &mut dst_all[y * dst_stride..(y + 1) * dst_stride];
            for (sp, dp) in src_row
                .as_chunks::<4>()
                .0
                .iter()
                .zip(dst_row.as_chunks_mut::<3>().0.iter_mut())
            {
                dp[0] = sp[2];
                dp[1] = sp[1];
                dp[2] = sp[0];
            }
        }
        // SAFETY: Paired with `Lock` above.
        unsafe {
            let _ = buf.Unlock();
        }
        return Some(rgb);
    }
    None
}

/// Final fallback video cover extractor via short-lived `frame-tools video-thumb` (`libmpv`).
///
/// Handles containers and codecs that Windows Shell and Media Foundation reject — notably open-GOP
/// MP4 files with an empty `stss` sync-sample table (`stss count=0`), `.webm` (VP8/VP9/AV1),
/// `.mkv`, and HEVC without Microsoft's paid codec extension — without mapping `libmpv-2.dll` into
/// the long-lived `frame-ui` process.
fn extract_video_frame_worker(path: &Path) -> Option<RgbImage> {
    static WORKER_THUMB_LOCK: Mutex<()> = Mutex::new(());
    static SEQ: AtomicU64 = AtomicU64::new(0);
    #[cfg(windows)]
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    #[cfg(windows)]
    let worker = crate::supervisor::resolve_worker_executable();
    #[cfg(target_os = "linux")]
    let worker = crate::linux::process::resolve_worker_executable();
    if !worker.is_file() {
        return None;
    }

    struct TempFileGuard(PathBuf);
    impl Drop for TempFileGuard {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    let _guard = WORKER_THUMB_LOCK.lock().ok()?;
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    #[cfg(windows)]
    let tmp_dir = std::env::temp_dir();
    // Not the shared `/tmp`: a predictable name there could be pre-planted as a symlink.
    #[cfg(target_os = "linux")]
    let tmp_dir = {
        let dir = thumbnail_cache_dir();
        fs::create_dir_all(&dir).ok()?;
        dir
    };
    let tmp =
        TempFileGuard(tmp_dir.join(format!("frame_ui_vthumb_{}_{seq}.jpg", std::process::id())));

    let mut command = Command::new(&worker);
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    let mut child = command
        .arg("video-thumb")
        .arg(path)
        .arg(&tmp.0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let deadline = Instant::now() + Duration::from_secs(6);
    let succeeded = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    if !succeeded {
        return None;
    }

    let bytes = fs::read(&tmp.0).ok()?;
    ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()
        .map(DynamicImage::into_rgb8)
}

fn build_video_thumbnail_jpeg(path: &Path) -> Option<Vec<u8>> {
    #[cfg(windows)]
    let rgb = extract_video_frame_shell(path)
        .or_else(|| extract_video_frame_mf(path))
        .or_else(|| extract_video_frame_worker(path))?;
    #[cfg(target_os = "linux")]
    let rgb = extract_video_frame_worker(path)?;
    let dyn_img = DynamicImage::ImageRgb8(rgb);
    let resized = if dyn_img.width() > 480 || dyn_img.height() > 270 {
        dyn_img.thumbnail(480, 270).to_rgb8()
    } else {
        dyn_img.to_rgb8()
    };
    let mut out = Vec::with_capacity(16 * 1024);
    let mut enc = JpegEncoder::new_with_quality(Cursor::new(&mut out), 84);
    enc.encode_image(&resized).ok()?;
    Some(out)
}

/// Encodes the first frame of `path` (image or local video) into a compact static JPEG thumbnail
/// composited over the dark card background (`#171a20`).
pub fn build_static_thumbnail_jpeg(path: &Path) -> Option<Vec<u8>> {
    if is_video_preview_path(path) {
        return build_video_thumbnail_jpeg(path);
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "svg" {
        return None;
    }
    let decoded: DynamicImage = ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    let thumb = if decoded.width() > 384 || decoded.height() > 216 {
        decoded.thumbnail(384, 216)
    } else {
        decoded
    };
    let rgba = thumb.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut rgb = RgbImage::new(w, h);
    const BG: [u16; 3] = [0x17, 0x1a, 0x20];
    for (x, y, px) in rgba.enumerate_pixels() {
        let a = u16::from(px[3]);
        if a == 255 {
            rgb.put_pixel(x, y, Rgb([px[0], px[1], px[2]]));
        } else if a == 0 {
            rgb.put_pixel(x, y, Rgb([BG[0] as u8, BG[1] as u8, BG[2] as u8]));
        } else {
            let inv = 255 - a;
            let r = ((u16::from(px[0]) * a + BG[0] * inv + 127) / 255) as u8;
            let g = ((u16::from(px[1]) * a + BG[1] * inv + 127) / 255) as u8;
            let b = ((u16::from(px[2]) * a + BG[2] * inv + 127) / 255) as u8;
            rgb.put_pixel(x, y, Rgb([r, g, b]));
        }
    }
    let mut out = Vec::with_capacity(12 * 1024);
    let mut enc = JpegEncoder::new_with_quality(Cursor::new(&mut out), 82);
    enc.encode_image(&rgb).ok()?;
    Some(out)
}

/// Temporary sibling of `cache_file`, unique per call: several protocol threads may build
/// the same thumbnail at once.
#[cfg(target_os = "linux")]
fn unique_tmp_path(cache_file: &Path) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    cache_file.with_extension(format!("{}.{seq}.tmp", std::process::id()))
}

/// [`build_static_thumbnail_jpeg`] that remembers failures (until the file changes and so
/// gets a new `cache_file` name, or the UI restarts): a broken video costs the worker
/// timeout only once.
#[cfg(target_os = "linux")]
fn build_unless_known_broken(cache_file: &Path, path: &Path) -> Option<Vec<u8>> {
    static BROKEN: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
    if BROKEN.lock().is_ok_and(|set| set.contains(cache_file)) {
        return None;
    }
    let jpeg = build_static_thumbnail_jpeg(path);
    // A missing worker is not the file's fault; try again once it is installed.
    if jpeg.is_none()
        && (!is_video_preview_path(path)
            || crate::linux::process::resolve_worker_executable().is_file())
        && let Ok(mut set) = BROKEN.lock()
    {
        set.insert(cache_file.to_path_buf());
    }
    jpeg
}

fn load_or_build_thumbnail(key: &str, path: &Path) -> Option<Vec<u8>> {
    let stamp = file_stamp(path)?;
    let cache_dir = thumbnail_cache_dir();
    let cache_file = cache_dir.join(format!("{key}_{stamp}.jpg"));
    if let Ok(cached) = fs::read(&cache_file)
        && !cached.is_empty()
    {
        return Some(cached);
    }
    #[cfg(windows)]
    let jpeg = build_static_thumbnail_jpeg(path)?;
    #[cfg(target_os = "linux")]
    let jpeg = build_unless_known_broken(&cache_file, path)?;
    if fs::create_dir_all(&cache_dir).is_ok() {
        #[cfg(windows)]
        let tmp = cache_dir.join(format!("{key}_{stamp}.{}.tmp", std::process::id()));
        #[cfg(target_os = "linux")]
        let tmp = unique_tmp_path(&cache_file);
        if fs::write(&tmp, &jpeg).is_ok() {
            let _ = fs::rename(&tmp, &cache_file);
        }
    }
    Some(jpeg)
}

fn serve_preview(
    previews: &PreviewRegistry,
    encoded_key: &str,
    query: Option<&str>,
) -> Response<Cow<'static, [u8]>> {
    let key = percent_decode(encoded_key);
    if key.is_empty() || key.contains('/') || key.contains('\\') || key.contains("..") {
        return Response::builder()
            .status(StatusCode::BAD_REQUEST)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(Cow::Borrowed(b"Invalid preview key".as_slice()))
            .unwrap_or_else(|_| Response::new(Cow::Borrowed(b"".as_slice())));
    }

    let Some(path) = previews.get(&key) else {
        return not_found("Preview not registered");
    };

    let want_thumb =
        query.is_some_and(|q| q.split('&').any(|kv| kv.eq_ignore_ascii_case("mode=thumb")));
    let has_version = query.is_some_and(|q| q.split('&').any(|kv| kv.starts_with("v=")));
    let cache_control = if has_version {
        "public, max-age=31536000, immutable"
    } else {
        "no-store"
    };

    let is_video = is_video_preview_path(&path);
    if (want_thumb || is_video)
        && let Some(jpeg) = load_or_build_thumbnail(&key, &path)
    {
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "image/jpeg")
            .header(header::CACHE_CONTROL, cache_control)
            .body(Cow::Owned(jpeg))
            .unwrap_or_else(|_| Response::new(Cow::Borrowed(b"".as_slice())));
    }
    if is_video {
        return not_found("Video preview unavailable");
    }

    let Ok(bytes) = fs::read(&path) else {
        return not_found("Preview file missing");
    };

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime_for_image(&path))
        .header(header::CACHE_CONTROL, cache_control)
        .body(Cow::Owned(bytes))
        .unwrap_or_else(|_| Response::new(Cow::Borrowed(b"".as_slice())))
}

fn text_response(
    status: StatusCode,
    content_type: &'static str,
    body: &'static str,
) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "no-store")
        .body(Cow::Borrowed(body.as_bytes()))
        .unwrap_or_else(|_| Response::new(Cow::Borrowed(b"".as_slice())))
}

fn not_found(msg: &'static str) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Cow::Borrowed(msg.as_bytes()))
        .unwrap_or_else(|_| Response::new(Cow::Borrowed(b"".as_slice())))
}

/// Maps image file extensions to HTTP MIME types.
#[must_use]
pub fn mime_for_image(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "gif" => "image/gif",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

/// Minimal RFC 3986 percent-decoder for preview IDs in URL paths.
#[must_use]
pub fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn only_the_embedded_origin_is_trusted() {
        assert!(is_trusted_ui_url(UI_ENTRY_URL));
        assert!(is_trusted_ui_url("frameui://localhost/"));
        for url in [
            "frameui://localhost",
            "frameui://localhost.evil/",
            "frameui://localhost@evil/",
            "https://frameui.localhost/",
            "https://example.org/?frameui://localhost/",
            "about:blank",
            "file:///etc/passwd",
        ] {
            assert!(!is_trusted_ui_url(url), "{url}");
        }
    }

    /// The UI shell serves requests from worker threads.
    #[cfg(target_os = "linux")]
    #[test]
    fn requests_can_be_served_concurrently_off_the_main_thread() {
        let dir = std::env::temp_dir().join(format!("frame-ui-threads-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let broken = dir.join("broken.png");
        fs::write(&broken, b"not an image").unwrap();
        let registry = PreviewRegistry::default();
        registry.replace_all(HashMap::from([("broken".to_string(), broken)]));
        std::thread::scope(|scope| {
            for _ in 0..4 {
                let registry = registry.clone();
                scope.spawn(move || {
                    let request = Request::builder()
                        .uri(format!("{UI_ORIGIN}/app.js"))
                        .body(Vec::new())
                        .unwrap();
                    let response = serve_ui_request(&registry, "en", &request);
                    assert_eq!(response.status(), StatusCode::OK);
                });
            }
        });
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn serves_requests_addressed_to_the_webkit_origin() {
        let registry = PreviewRegistry::default();
        for (path, status) in [
            ("index.html", StatusCode::OK),
            ("app.js", StatusCode::OK),
            ("preview/..%2F..%2Fetc%2Fpasswd", StatusCode::BAD_REQUEST),
            ("preview/unknown?mode=thumb", StatusCode::NOT_FOUND),
            ("../Cargo.toml", StatusCode::NOT_FOUND),
        ] {
            let request = Request::builder()
                .uri(format!("{UI_ORIGIN}/{path}"))
                .body(Vec::new())
                .unwrap();
            assert_eq!(
                serve_ui_request(&registry, "en", &request).status(),
                status,
                "{path}"
            );
        }
        // Root-relative asset references work under both custom-protocol origins.
        assert!(!INDEX_HTML.contains("frameui.localhost"));
        assert!(!APP_JS.contains("frameui.localhost"));
    }

    #[test]
    fn maps_image_mime_types_and_blocks_preview_traversal() {
        assert_eq!(mime_for_image(Path::new("preview.gif")), "image/gif");
        assert_eq!(mime_for_image(Path::new("preview.JPG")), "image/jpeg");
        assert_eq!(mime_for_image(Path::new("preview.png")), "image/png");
        assert_eq!(mime_for_image(Path::new("preview.webp")), "image/webp");

        let registry = PreviewRegistry::default();
        let bad_req = Request::builder()
            .uri("https://frameui.localhost/preview/..%2Fsecret.png")
            .body(Vec::new())
            .unwrap();
        let resp = serve_ui_request(&registry, "en", &bad_req);
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        let missing_req = Request::builder()
            .uri("https://frameui.localhost/preview/nonexistent")
            .body(Vec::new())
            .unwrap();
        let resp2 = serve_ui_request(&registry, "en", &missing_req);
        assert_eq!(resp2.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn serves_embedded_ui_assets_and_registered_preview() {
        let dir = std::env::temp_dir().join("frame_ui_proto_test");
        let _ = fs::create_dir_all(&dir);
        let gif = dir.join("preview.gif");
        let sample = b"GIF89a";
        fs::write(&gif, sample).unwrap();

        let registry = PreviewRegistry::default();
        let mut map = HashMap::new();
        map.insert("item_0".to_string(), gif.clone());
        registry.replace_all(map);

        let html_req = Request::builder()
            .uri("https://frameui.localhost/index.html")
            .body(Vec::new())
            .unwrap();
        assert_eq!(
            serve_ui_request(&registry, "en", &html_req).status(),
            StatusCode::OK
        );

        let i18n_req = Request::builder()
            .uri("https://frameui.localhost/i18n/zh-CN.json")
            .body(Vec::new())
            .unwrap();
        assert_eq!(
            serve_ui_request(&registry, "en", &i18n_req).status(),
            StatusCode::NOT_FOUND
        );
        let i18n_resp = serve_ui_request(&registry, "zh-CN", &i18n_req);
        assert_eq!(i18n_resp.status(), StatusCode::OK);
        assert_eq!(
            i18n_resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/json; charset=utf-8"
        );
        let value: serde_json::Value = serde_json::from_slice(i18n_resp.body()).unwrap();
        assert_eq!(
            value.get("tray.exit").and_then(serde_json::Value::as_str),
            Some("退出")
        );

        let tr_req = Request::builder()
            .uri("https://frameui.localhost/i18n/tr.json")
            .body(Vec::new())
            .unwrap();
        assert_eq!(
            serve_ui_request(&registry, "en", &tr_req).status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            serve_ui_request(&registry, "zh-CN", &tr_req).status(),
            StatusCode::NOT_FOUND
        );
        let tr_resp = serve_ui_request(&registry, "tr", &tr_req);
        assert_eq!(tr_resp.status(), StatusCode::OK);
        assert_eq!(
            tr_resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/json; charset=utf-8"
        );
        let tr_value: serde_json::Value = serde_json::from_slice(tr_resp.body()).unwrap();
        assert_eq!(
            tr_value
                .get("tray.exit")
                .and_then(serde_json::Value::as_str),
            Some("Çıkış")
        );

        let prev_req = Request::builder()
            .uri("https://frameui.localhost/preview/item_0")
            .body(Vec::new())
            .unwrap();
        let prev_resp = serve_ui_request(&registry, "en", &prev_req);
        assert_eq!(prev_resp.status(), StatusCode::OK);
        assert_eq!(
            prev_resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/gif"
        );
        assert_eq!(&prev_resp.body()[..], sample);

        // Verify `?mode=thumb&v=...` downscales a real PNG into a compact static JPEG with immutable caching.
        let png_path = dir.join("big.png");
        let img = RgbImage::from_fn(800, 450, |x, y| {
            Rgb([(x % 256) as u8, (y % 256) as u8, 128])
        });
        img.save(&png_path).unwrap();
        let mut map2 = HashMap::new();
        map2.insert("thumb_test".to_string(), png_path.clone());
        registry.replace_all(map2);

        let thumb_req = Request::builder()
            .uri("https://frameui.localhost/preview/thumb_test?mode=thumb&v=1_1")
            .body(Vec::new())
            .unwrap();
        let thumb_resp = serve_ui_request(&registry, "en", &thumb_req);
        assert_eq!(thumb_resp.status(), StatusCode::OK);
        assert_eq!(
            thumb_resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/jpeg"
        );
        assert_eq!(
            thumb_resp.headers().get(header::CACHE_CONTROL).unwrap(),
            "public, max-age=31536000, immutable"
        );
        assert!(thumb_resp.body().starts_with(&[0xFF, 0xD8, 0xFF]));

        assert!(is_video_preview_path(Path::new("clip.mp4")));
        assert!(is_video_preview_path(Path::new("LOOP.WEBM")));
        assert!(!is_video_preview_path(Path::new("preview.jpg")));

        // Verify corrupt/empty `.mp4` returns `None` + 404 without dumping raw bytes as image.
        let fake_mp4 = dir.join("corrupt.mp4");
        fs::write(&fake_mp4, b"not-a-valid-mp4").unwrap();
        assert!(build_static_thumbnail_jpeg(&fake_mp4).is_none());
        let mut map3 = HashMap::new();
        map3.insert("vid_bad".to_string(), fake_mp4);
        registry.replace_all(map3);
        let bad_vid_req = Request::builder()
            .uri("https://frameui.localhost/preview/vid_bad?mode=thumb&v=1_1")
            .body(Vec::new())
            .unwrap();
        assert_eq!(
            serve_ui_request(&registry, "en", &bad_vid_req).status(),
            StatusCode::NOT_FOUND
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extracts_jpeg_cover_from_local_mp4_when_available() {
        let Some(sample_str) = std::env::var_os("FRAME_TEST_VIDEO") else {
            return;
        };
        let sample = PathBuf::from(sample_str);
        if !sample.is_file() {
            return;
        }
        let jpeg = build_static_thumbnail_jpeg(&sample)
            .unwrap_or_else(|| panic!("video cover extraction failed for {}", sample.display()));
        assert!(jpeg.starts_with(&[0xFF, 0xD8, 0xFF]));
        assert!(jpeg.len() > 2048);
    }
}
