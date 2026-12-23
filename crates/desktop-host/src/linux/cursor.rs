//! Optional global cursor metadata for layer-shell wallpapers.

use std::collections::BTreeMap;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use wayland_client::backend::WaylandError;
use wayland_client::protocol::{wl_callback, wl_output, wl_pointer, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::ext::image_capture_source::v1::client::ext_image_capture_source_v1::ExtImageCaptureSourceV1;
use wayland_protocols::ext::image_capture_source::v1::client::ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1;
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_cursor_session_v1::{self, ExtImageCopyCaptureCursorSessionV1};
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1;

use super::hyprland::{query_cursor, socket_directory};
use super::threads::join_bounded;
use super::wayland::WaylandState;
use crate::{CursorSnapshot, MonitorInfo};

const IPC_SAMPLE_INTERVAL: Duration = Duration::from_millis(33);
const IPC_IDLE: Duration = Duration::from_millis(250);
const METADATA_STARTUP_TIMEOUT: Duration = Duration::from_secs(1);
const METADATA_WAIT: Timespec = Timespec {
    tv_sec: 0,
    tv_nsec: 250_000_000,
};

struct CursorOutput<'a> {
    monitor: &'a MonitorInfo,
    origin: (i32, i32),
    logical_size: (i32, i32),
}

#[derive(Debug, PartialEq)]
enum CursorReport {
    Metadata {
        positions: Vec<(isize, (i32, i32))>,
        logical: bool,
    },
    Global((i32, i32)),
}

fn project_cursor(report: &CursorReport, outputs: &[CursorOutput<'_>]) -> Option<CursorSnapshot> {
    outputs.iter().find_map(|output| {
        let (position, logical) = match report {
            CursorReport::Metadata { positions, logical } => (
                positions
                    .iter()
                    .find(|(id, _)| *id == output.monitor.handle)?
                    .1,
                *logical,
            ),
            CursorReport::Global((x, y)) => (
                (
                    x.checked_sub(output.origin.0)?,
                    y.checked_sub(output.origin.1)?,
                ),
                true,
            ),
        };
        let physical_size = (
            i32::try_from(output.monitor.bounds.width()).ok()?,
            i32::try_from(output.monitor.bounds.height()).ok()?,
        );
        let extent = if logical {
            output.logical_size
        } else {
            physical_size
        };
        if position.0 < 0 || position.1 < 0 || position.0 >= extent.0 || position.1 >= extent.1 {
            return None;
        }
        let normalized = (
            position.0 as f64 / f64::from(extent.0),
            position.1 as f64 / f64::from(extent.1),
        );
        let scale = |fraction: f64, size: i32| {
            ((fraction * f64::from(size)).round() as i32).clamp(0, size.saturating_sub(1))
        };
        if physical_size.0 <= 0
            || physical_size.1 <= 0
            || output.logical_size.0 <= 0
            || output.logical_size.1 <= 0
        {
            return None;
        }
        let local_px = (
            scale(normalized.0, physical_size.0),
            scale(normalized.1, physical_size.1),
        );
        Some(CursorSnapshot {
            monitor_device: output.monitor.device_name.clone(),
            screen_xy: (
                output.monitor.bounds.left.checked_add(local_px.0)?,
                output.monitor.bounds.top.checked_add(local_px.1)?,
            ),
            local_px,
            normalized_xy: (normalized.0 as f32, normalized.1 as f32),
            over_desktop: false,
        })
    })
}

struct Cache {
    requested_at: Instant,
    report: Option<CursorReport>,
}

pub(crate) struct CursorWatch {
    cache: Arc<Mutex<Cache>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl CursorWatch {
    pub(crate) fn start() -> Self {
        let cache = Arc::new(Mutex::new(Cache {
            requested_at: Instant::now(),
            report: None,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let worker = thread::Builder::new()
            .name("frame-cursor-watch".into())
            .spawn({
                let cache = Arc::clone(&cache);
                let stop = Arc::clone(&stop);
                move || watch(&cache, &stop)
            })
            .ok();
        Self {
            cache,
            stop,
            worker,
        }
    }

    pub(crate) fn request(&self) {
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        let was_idle = cache.requested_at.elapsed() >= IPC_IDLE;
        cache.requested_at = Instant::now();
        if was_idle && let Some(worker) = &self.worker {
            worker.thread().unpark();
        }
    }

    pub(crate) fn snapshot(
        &self,
        state: &WaylandState,
        monitors: &[MonitorInfo],
    ) -> Option<CursorSnapshot> {
        let cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        let report = cache.report.as_ref()?;
        let output_state = state.output_state();
        let outputs: Vec<_> = output_state
            .outputs()
            .filter_map(|output| {
                let info = output_state.info(&output)?;
                let monitor = monitors
                    .iter()
                    .find(|monitor| monitor.handle == info.id as isize)?;
                let scale = info.scale_factor.max(1);
                let physical = (
                    i32::try_from(monitor.bounds.width()).ok()?,
                    i32::try_from(monitor.bounds.height()).ok()?,
                );
                Some(CursorOutput {
                    monitor,
                    origin: info.logical_position.unwrap_or(info.location),
                    logical_size: info
                        .logical_size
                        .unwrap_or((physical.0 / scale, physical.1 / scale)),
                })
            })
            .collect();
        project_cursor(report, &outputs)
    }
}

impl Drop for CursorWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            join_bounded(worker, "cursor metadata");
        }
    }
}

fn watch(cache: &Mutex<Cache>, stop: &AtomicBool) {
    let hyprland = socket_directory();
    // Hyprland 0.56 reports metadata in logical coordinates, contrary to the protocol.
    metadata_loop(cache, stop, hyprland.is_some());
    cache.lock().unwrap_or_else(PoisonError::into_inner).report = None;
    let Some(directory) = hyprland else { return };
    if !stop.load(Ordering::Acquire) {
        tracing::debug!("cursor metadata unavailable; using Hyprland IPC");
    }
    let path = directory.join(".socket.sock");
    while !stop.load(Ordering::Acquire) {
        let requested = cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .requested_at
            .elapsed()
            < IPC_IDLE;
        let delay = if requested {
            let report = query_cursor(&path).map(CursorReport::Global);
            cache.lock().unwrap_or_else(PoisonError::into_inner).report = report;
            IPC_SAMPLE_INTERVAL
        } else {
            cache.lock().unwrap_or_else(PoisonError::into_inner).report = None;
            IPC_IDLE
        };
        // A continuous stream of frame requests must not bypass the polling interval.
        let until = Instant::now() + delay;
        while !stop.load(Ordering::Acquire) {
            let remaining = until.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            thread::park_timeout(remaining);
            if !requested {
                break;
            }
        }
    }
}

struct Session {
    source: ExtImageCaptureSourceV1,
    cursor: ExtImageCopyCaptureCursorSessionV1,
    position: Option<(i32, i32)>,
}

impl Session {
    fn destroy(self) {
        self.cursor.destroy();
        self.source.destroy();
    }
}

#[derive(Default)]
struct MetadataState {
    ready: bool,
    sources: Option<(u32, ExtOutputImageCaptureSourceManagerV1)>,
    capture: Option<(u32, ExtImageCopyCaptureManagerV1)>,
    outputs: BTreeMap<u32, wl_output::WlOutput>,
    seats: BTreeMap<u32, (wl_seat::WlSeat, bool)>,
    pointer: Option<(u32, wl_pointer::WlPointer)>,
    sessions: BTreeMap<u32, Session>,
}

impl MetadataState {
    fn supported(&self) -> bool {
        self.sources.is_some() && self.capture.is_some()
    }

    fn sync_sessions(&mut self, qh: &QueueHandle<Self>) {
        let (Some((_, sources)), Some((_, capture))) = (&self.sources, &self.capture) else {
            return;
        };
        let seat = self.seats.iter().find(|(_, (_, capable))| *capable);
        let seat_id = seat.map(|(id, _)| *id);
        if self.pointer.as_ref().map(|(id, _)| *id) != seat_id {
            for (_, session) in std::mem::take(&mut self.sessions) {
                session.destroy();
            }
            if let Some((_, pointer)) = self.pointer.take()
                && pointer.version() >= 3
            {
                pointer.release();
            }
            if let Some((&id, (seat, _))) = seat {
                self.pointer = Some((id, seat.get_pointer(qh, ())));
            }
        }
        let Some((_, pointer)) = &self.pointer else {
            return;
        };
        for (&id, output) in &self.outputs {
            self.sessions.entry(id).or_insert_with(|| {
                let source = sources.create_source(output, qh, ());
                let cursor = capture.create_pointer_cursor_session(&source, pointer, qh, id);
                Session {
                    source,
                    cursor,
                    position: None,
                }
            });
        }
    }

    fn report(&self, logical: bool) -> CursorReport {
        CursorReport::Metadata {
            positions: self
                .sessions
                .iter()
                .filter_map(|(&id, session)| Some((id as isize, session.position?)))
                .collect(),
            logical,
        }
    }
}

fn metadata_loop(cache: &Mutex<Cache>, stop: &AtomicBool, logical: bool) {
    let Ok(conn) = Connection::connect_to_env() else {
        return;
    };
    let mut queue = conn.new_event_queue::<MetadataState>();
    let qh = queue.handle();
    let display = conn.display();
    let _registry = display.get_registry(&qh, ());
    display.sync(&qh, ());
    let mut state = MetadataState::default();
    let started = Instant::now();
    while !stop.load(Ordering::Acquire) {
        let Ok(dispatched) = queue.dispatch_pending(&mut state) else {
            return;
        };
        if !state.ready && started.elapsed() >= METADATA_STARTUP_TIMEOUT {
            return;
        }
        if state.ready && dispatched > 0 {
            if !state.supported() {
                return;
            }
            state.sync_sessions(&qh);
            let report = state.report(logical);
            let mut cache = cache.lock().unwrap_or_else(PoisonError::into_inner);
            if cache.report.as_ref() != Some(&report) {
                cache.report = Some(report);
            }
        }
        if conn.flush().is_err() {
            return;
        }
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        let mut fds = [PollFd::new(&conn, PollFlags::IN)];
        match poll(&mut fds, Some(&METADATA_WAIT)) {
            Ok(0) => continue,
            Ok(_) => match guard.read() {
                Ok(_) => {}
                Err(WaylandError::Io(err)) if err.kind() == io::ErrorKind::WouldBlock => {}
                Err(_) => return,
            },
            Err(rustix::io::Errno::INTR) => continue,
            Err(_) => return,
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for MetadataState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => match interface.as_str() {
                "wl_output" => {
                    state
                        .outputs
                        .insert(name, registry.bind(name, version.min(3), qh, ()));
                }
                "wl_seat" => {
                    state
                        .seats
                        .insert(name, (registry.bind(name, version.min(5), qh, name), false));
                }
                "ext_output_image_capture_source_manager_v1" => {
                    state.sources = Some((name, registry.bind(name, 1, qh, ())));
                }
                "ext_image_copy_capture_manager_v1" => {
                    state.capture = Some((name, registry.bind(name, 1, qh, ())));
                }
                _ => {}
            },
            wl_registry::Event::GlobalRemove { name } => {
                if let Some(session) = state.sessions.remove(&name) {
                    session.destroy();
                }
                if let Some(output) = state.outputs.remove(&name)
                    && output.version() >= 3
                {
                    output.release();
                }
                if let Some((seat, _)) = state.seats.remove(&name)
                    && seat.version() >= 5
                {
                    seat.release();
                }
                if state.sources.as_ref().is_some_and(|(id, _)| *id == name) {
                    state.sources = None;
                }
                if state.capture.as_ref().is_some_and(|(id, _)| *id == name) {
                    state.capture = None;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for MetadataState {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.ready = true;
    }
}

impl Dispatch<wl_seat::WlSeat, u32> for MetadataState {
    fn event(
        state: &mut Self,
        _: &wl_seat::WlSeat,
        event: wl_seat::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(capabilities),
        } = event
            && let Some((_, capable)) = state.seats.get_mut(id)
        {
            *capable = capabilities.contains(wl_seat::Capability::Pointer);
        }
    }
}

impl Dispatch<ExtImageCopyCaptureCursorSessionV1, u32> for MetadataState {
    fn event(
        state: &mut Self,
        cursor: &ExtImageCopyCaptureCursorSessionV1,
        event: ext_image_copy_capture_cursor_session_v1::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(session) = state
            .sessions
            .get_mut(id)
            .filter(|session| session.cursor == *cursor)
        else {
            return;
        };
        match event {
            ext_image_copy_capture_cursor_session_v1::Event::Enter
            | ext_image_copy_capture_cursor_session_v1::Event::Leave => session.position = None,
            ext_image_copy_capture_cursor_session_v1::Event::Position { x, y } => {
                session.position = Some((x, y))
            }
            _ => {}
        }
    }
}

delegate_noop!(MetadataState: ignore wl_output::WlOutput);
delegate_noop!(MetadataState: ignore wl_pointer::WlPointer);
delegate_noop!(MetadataState: ignore ExtImageCaptureSourceV1);
delegate_noop!(MetadataState: ignore ExtOutputImageCaptureSourceManagerV1);
delegate_noop!(MetadataState: ignore ExtImageCopyCaptureManagerV1);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PixelRect;

    fn monitor(name: &str, handle: isize, rect: PixelRect) -> MonitorInfo {
        MonitorInfo {
            device_name: name.into(),
            handle,
            bounds: rect,
            work_area: rect,
            dpi_x: 96,
            dpi_y: 96,
            is_primary: false,
        }
    }

    #[test]
    fn logical_metadata_scales_to_the_correct_output() {
        let first = monitor("eDP-1", 1, PixelRect::new(0, 0, 1920, 1080));
        let second = monitor("DP-1", 2, PixelRect::new(-2160, 0, 0, 3840));
        let outputs = [
            CursorOutput {
                monitor: &first,
                origin: (0, 0),
                logical_size: (1536, 864),
            },
            CursorOutput {
                monitor: &second,
                origin: (-1440, 0),
                logical_size: (1440, 2560),
            },
        ];
        let report = CursorReport::Metadata {
            positions: vec![(1, (-1, 100)), (2, (720, 1280))],
            logical: true,
        };
        let result = project_cursor(&report, &outputs).expect("cursor on rotated second output");
        assert_eq!(result.monitor_device, "DP-1");
        assert_eq!(result.screen_xy, (-1080, 1920));
        assert_eq!(result.local_px, (1080, 1920));
        assert_eq!(result.normalized_xy, (0.5, 0.5));
        assert!(!result.over_desktop);
    }

    #[test]
    fn specification_pixel_metadata_is_not_scaled_twice() {
        let monitor = monitor("DP-1", 1, PixelRect::new(0, 0, 1920, 1080));
        let output = CursorOutput {
            monitor: &monitor,
            origin: (100, 20),
            logical_size: (1536, 864),
        };
        let report = CursorReport::Metadata {
            positions: vec![(1, (960, 540))],
            logical: false,
        };
        let result = project_cursor(&report, &[output]).expect("cursor on output");
        assert_eq!(result.local_px, (960, 540));
        assert_eq!(result.screen_xy, (960, 540));
    }

    #[test]
    fn fallback_uses_logical_layout_and_ignores_other_outputs() {
        let monitor = monitor("DP-1", 1, PixelRect::new(-1920, 0, 0, 1080));
        let output = CursorOutput {
            monitor: &monitor,
            origin: (-1536, 0),
            logical_size: (1536, 864),
        };
        let result = project_cursor(&CursorReport::Global((-768, 432)), &[output]).unwrap();
        assert_eq!(result.screen_xy, (-960, 540));
        assert_eq!(result.local_px, (960, 540));
    }

    #[test]
    fn cursor_image_overlap_and_missing_output_do_not_produce_a_snapshot() {
        let monitor = monitor("DP-1", 1, PixelRect::new(0, 0, 1920, 1080));
        let output = CursorOutput {
            monitor: &monitor,
            origin: (0, 0),
            logical_size: (1536, 864),
        };
        let report = CursorReport::Metadata {
            positions: vec![(1, (1536, 0)), (2, (100, 100))],
            logical: true,
        };
        assert!(project_cursor(&report, &[output]).is_none());
    }

    #[test]
    #[ignore = "needs a pointer on a layer-shell compositor supporting cursor metadata"]
    fn layer_shell_cursor_metadata_live() {
        let (_conn, _queue, state) = super::super::wayland::connect().expect("Wayland connection");
        let monitors = super::super::monitor::monitors_from_state(&state);
        let watch = CursorWatch::start();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            watch.request();
            if let Some(snapshot) = watch.snapshot(&state, &monitors) {
                assert!(!snapshot.over_desktop);
                assert!(
                    monitors
                        .iter()
                        .any(|monitor| monitor.device_name == snapshot.monitor_device)
                );
                assert!((0.0..=1.0).contains(&snapshot.normalized_xy.0));
                assert!((0.0..=1.0).contains(&snapshot.normalized_xy.1));
                assert!(matches!(
                    watch
                        .cache
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .report,
                    Some(CursorReport::Metadata { .. })
                ));
                println!("cursor metadata: {snapshot:?}");
                break;
            }
            assert!(
                Instant::now() < deadline,
                "cursor metadata did not report a position"
            );
            thread::sleep(Duration::from_millis(10));
        }
        let mut host =
            crate::DesktopHost::new(crate::DesktopHostConfig::default()).expect("wallpaper host");
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            assert!(!host.poll_events(false).expect("poll").quit_requested);
            if let Some(snapshot) = host.sample_cursor_now() {
                assert!(!snapshot.over_desktop);
                assert!((0.0..=1.0).contains(&snapshot.normalized_xy.0));
                assert!((0.0..=1.0).contains(&snapshot.normalized_xy.1));
                println!("host cursor: {snapshot:?}");
                break;
            }
            assert!(
                Instant::now() < deadline,
                "host cursor did not report a position"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }
}
