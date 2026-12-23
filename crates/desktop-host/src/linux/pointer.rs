//! Primary-button input scoped to a wallpaper surface.

use std::cell::Cell;

use smithay_client_toolkit::seat::pointer::{
    BTN_LEFT, CursorIcon, PointerEvent, PointerEventKind, PointerHandler, ThemeSpec,
};
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{delegate_pointer, delegate_seat, delegate_shm};
use wayland_client::protocol::{wl_pointer, wl_seat};
use wayland_client::{Connection, Proxy, QueueHandle};

use super::wayland::WaylandState;
use crate::{CursorSnapshot, MonitorInfo};

#[derive(Debug, Default)]
pub(crate) struct PointerInput {
    focus: Option<(u32, (f64, f64))>,
    held: Cell<bool>,
    pressed: Cell<bool>,
    downs: Cell<u32>,
    ups: Cell<u32>,
}

impl PointerInput {
    pub(crate) fn enter(&mut self, surface: u32, position: (f64, f64)) {
        self.clear();
        self.focus = Some((surface, position));
    }
    pub(crate) fn motion(&mut self, surface: u32, position: (f64, f64)) {
        if let Some((focused, current)) = self.focus.as_mut()
            && *focused == surface
        {
            *current = position;
        }
    }

    pub(crate) fn button(&self, surface: u32, down: bool) {
        if !self.focus.is_some_and(|(focused, _)| focused == surface)
            || self.held.replace(down) == down
        {
            return;
        }
        if down {
            self.pressed.set(true);
            self.downs.set(self.downs.get().saturating_add(1));
        } else {
            self.ups.set(self.ups.get().saturating_add(1));
        }
    }

    pub(crate) fn leave(&mut self, surface: u32) {
        if self.focus.is_some_and(|(focused, _)| focused == surface) {
            self.clear();
        }
    }

    pub(crate) fn clear_buttons(&self) {
        self.held.set(false);
        self.pressed.set(false);
        self.downs.set(0);
        self.ups.set(0);
    }

    pub(crate) fn clear(&mut self) {
        self.focus = None;
        self.clear_buttons();
    }

    pub(crate) fn focus(&self) -> Option<(u32, (f64, f64))> {
        self.focus
    }
    pub(crate) fn poll_left(&self) -> (bool, bool) {
        (self.held.get(), self.pressed.replace(false))
    }
    pub(crate) fn take_events(&self) -> (u32, u32) {
        (self.downs.replace(0), self.ups.replace(0))
    }
}

impl WaylandState {
    pub(crate) fn request_pointer(&mut self, qh: &QueueHandle<Self>) {
        if !self.pointer_requested {
            self.pointer_requested = true;
            self.attach_pointer(qh, None);
        }
    }

    fn attach_pointer(&mut self, qh: &QueueHandle<Self>, excluded: Option<&wl_seat::WlSeat>) {
        if !self.pointer_requested || self.pointer.is_some() || !self.has_layer_shell() {
            return;
        }
        let Some(shm) = self.shm.as_ref() else {
            return;
        };
        let Some(seat) = self.seat_state.seats().find(|seat| {
            excluded != Some(seat)
                && self
                    .seat_state
                    .info(seat)
                    .is_some_and(|info| info.has_pointer)
        }) else {
            return;
        };
        let surface = self.compositor_state.create_surface(qh);
        match self.seat_state.get_pointer_with_theme(
            qh,
            &seat,
            shm.wl_shm(),
            surface.clone(),
            ThemeSpec::default(),
        ) {
            Ok(pointer) => self.pointer = Some((seat, pointer)),
            Err(error) => {
                surface.destroy();
                tracing::debug!(%error, "could not bind wallpaper pointer");
            }
        }
    }

    fn detach_pointer(&mut self, qh: &QueueHandle<Self>, seat: &wl_seat::WlSeat) {
        if self
            .pointer
            .as_ref()
            .is_some_and(|(current, _)| current == seat)
        {
            self.pointer = None;
            self.pointer_input.clear();
            self.attach_pointer(qh, Some(seat));
        }
    }
}

impl SeatHandler for WaylandState {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Pointer {
            self.attach_pointer(qh, None);
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Pointer {
            self.detach_pointer(qh, &seat);
        }
    }

    fn remove_seat(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        self.detach_pointer(qh, &seat);
    }
}

impl PointerHandler for WaylandState {
    fn pointer_frame(
        &mut self,
        conn: &Connection,
        _: &QueueHandle<Self>,
        pointer: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        let Some((_, themed)) = self.pointer.as_ref() else {
            return;
        };
        if themed.pointer() != pointer {
            return;
        }
        for event in events {
            let id = event.surface.id();
            let surface = id.protocol_id();
            if matches!(event.kind, PointerEventKind::Leave { .. }) {
                self.pointer_input.leave(surface);
                continue;
            }
            if !self
                .window_shared(&id)
                .is_some_and(|window| window.pointer_enabled())
            {
                continue;
            }
            match event.kind {
                PointerEventKind::Enter { .. } => {
                    self.pointer_input.enter(surface, event.position);
                    if let Err(error) = themed.set_cursor(conn, CursorIcon::Default) {
                        tracing::debug!(%error, "could not set wallpaper cursor icon");
                    }
                }
                PointerEventKind::Motion { .. } => {
                    self.pointer_input.motion(surface, event.position)
                }
                PointerEventKind::Press {
                    button: BTN_LEFT, ..
                } => {
                    self.pointer_input.motion(surface, event.position);
                    self.pointer_input.button(surface, true);
                }
                PointerEventKind::Release {
                    button: BTN_LEFT, ..
                } => {
                    self.pointer_input.motion(surface, event.position);
                    self.pointer_input.button(surface, false);
                }
                _ => {}
            }
        }
    }
}

impl ShmHandler for WaylandState {
    fn shm_state(&mut self) -> &mut Shm {
        self.shm.as_mut().expect("shm is bound before dispatch")
    }
}

delegate_pointer!(WaylandState);
delegate_seat!(WaylandState);
delegate_shm!(WaylandState);

pub(crate) fn focused_cursor_snapshot(
    position: (f64, f64),
    logical_size: (u32, u32),
    monitor: &MonitorInfo,
) -> CursorSnapshot {
    let axis = |value: f64, extent: u32, physical: u32| {
        let normalized = (value / f64::from(extent.max(1))).clamp(0.0, 1.0);
        let pixel = (normalized * f64::from(physical))
            .round()
            .min(f64::from(physical.saturating_sub(1))) as i32;
        (pixel, normalized as f32)
    };
    let (x, norm_x) = axis(position.0, logical_size.0, monitor.bounds.width());
    let (y, norm_y) = axis(position.1, logical_size.1, monitor.bounds.height());
    CursorSnapshot {
        monitor_device: monitor.device_name.clone(),
        screen_xy: (
            monitor.bounds.left.saturating_add(x),
            monitor.bounds.top.saturating_add(y),
        ),
        local_px: (x, y),
        normalized_xy: (norm_x, norm_y),
        over_desktop: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focused_pointer_uses_fractional_surface_scale_and_clamps_drag() {
        use crate::PixelRect;
        let monitor = MonitorInfo {
            handle: 1,
            device_name: "DP-2".into(),
            bounds: PixelRect::new(-2000, 0, 0, 1000),
            work_area: PixelRect::new(-2000, 0, 0, 1000),
            dpi_x: 120,
            dpi_y: 120,
            is_primary: false,
        };
        let snapshot = focused_cursor_snapshot((400.0, 200.0), (1600, 800), &monitor);
        assert_eq!(snapshot.monitor_device, "DP-2");
        assert_eq!(snapshot.screen_xy, (-1500, 250));
        assert_eq!(snapshot.local_px, (500, 250));
        assert_eq!(snapshot.normalized_xy, (0.25, 0.25));
        assert!(snapshot.over_desktop);

        let dragged = focused_cursor_snapshot((-25.0, 820.0), (1600, 800), &monitor);
        assert_eq!(dragged.local_px, (0, 999));
        assert_eq!(dragged.normalized_xy, (0.0, 1.0));
    }

    #[test]
    fn clearing_buttons_after_pause_keeps_focus_but_discards_input() {
        let mut pointer = PointerInput::default();
        pointer.enter(7, (10.0, 20.0));
        pointer.button(7, true);
        pointer.clear_buttons();
        assert_eq!(pointer.focus(), Some((7, (10.0, 20.0))));
        assert_eq!(pointer.poll_left(), (false, false));
        assert_eq!(pointer.take_events(), (0, 0));
        pointer.button(7, false);
        assert_eq!(pointer.take_events(), (0, 0));
    }

    #[test]
    fn quick_tap_preserves_both_edges_until_consumed() {
        let mut pointer = PointerInput::default();
        pointer.enter(7, (10.0, 20.0));
        pointer.button(7, true);
        pointer.button(7, false);
        assert_eq!(pointer.poll_left(), (false, true));
        assert_eq!(pointer.take_events(), (1, 1));
        assert_eq!(pointer.poll_left(), (false, false));
        assert_eq!(pointer.take_events(), (0, 0));
    }

    #[test]
    fn motion_and_buttons_belong_to_focused_wallpaper() {
        let mut pointer = PointerInput::default();
        pointer.enter(7, (10.0, 20.0));
        pointer.motion(8, (99.0, 99.0));
        pointer.button(8, true);
        assert_eq!(pointer.focus(), Some((7, (10.0, 20.0))));
        assert_eq!(pointer.poll_left(), (false, false));
        pointer.button(7, true);
        pointer.motion(7, (30.0, 40.0));
        assert_eq!(pointer.focus(), Some((7, (30.0, 40.0))));
        assert_eq!(pointer.poll_left(), (true, true));
        assert_eq!(pointer.poll_left(), (true, false));
        pointer.leave(7);
        assert_eq!(pointer.focus(), None);
        assert_eq!(pointer.poll_left(), (false, false));
        assert_eq!(pointer.take_events(), (0, 0));
    }
}
