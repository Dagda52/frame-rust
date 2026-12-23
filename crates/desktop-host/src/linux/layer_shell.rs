//! Background-layer wallpaper surfaces for compositors advertising wlr-layer-shell.

use smithay_client_toolkit::compositor::{Region, Surface};
use smithay_client_toolkit::delegate_layer;
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShellHandler, LayerSurface, LayerSurfaceConfigure,
};
use wayland_client::{Connection, Proxy, QueueHandle};

use super::backend::{BackendKind, BackendMonitor, ShellBackend};
use super::hyprland::HyprlandWatch;
use super::signals::ShellState;
use super::wayland::WaylandState;
use crate::{DesktopHostError, MonitorInfo, Result};

/// Layer shell places windows directly; output discovery is handled by the Wayland host.
pub(crate) struct LayerShellBackend {
    hyprland: Option<HyprlandWatch>,
}

impl LayerShellBackend {
    pub(crate) fn new() -> Self {
        Self {
            hyprland: HyprlandWatch::start(),
        }
    }
}

impl ShellBackend for LayerShellBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::WlrLayerShell
    }

    fn monitor_layout(&self) -> Result<Vec<BackendMonitor>> {
        Ok(Vec::new())
    }

    fn take_layout_changed(&self) -> bool {
        false
    }

    fn latest_cursor(&self) -> Option<(i32, i32, i32)> {
        None
    }

    fn window_state(&self) -> Option<ShellState> {
        self.hyprland.as_ref()?.state()
    }

    fn window_state_pending(&self) -> bool {
        self.hyprland.as_ref().is_some_and(HyprlandWatch::pending)
    }

    fn take_window_state_changed(&self) -> bool {
        self.hyprland
            .as_ref()
            .is_some_and(HyprlandWatch::take_changed)
    }
}

pub(crate) fn create_surface(
    state: &WaylandState,
    qh: &QueueHandle<WaylandState>,
    surface: Surface,
    monitor: &MonitorInfo,
) -> Result<LayerSurface> {
    let shell = state
        .layer_shell
        .as_ref()
        .ok_or(DesktopHostError::Unsupported("wlr-layer-shell backend"))?;
    let outputs = state.output_state();
    let output = outputs
        .outputs()
        .find(|output| {
            outputs
                .info(output)
                .is_some_and(|info| info.id as isize == monitor.handle)
        })
        .ok_or_else(|| {
            DesktopHostError::Wayland(format!(
                "output {} is no longer available",
                monitor.device_name
            ))
        })?;
    let region = Region::new(&state.compositor_state)
        .map_err(|err| DesktopHostError::Wayland(format!("cannot create input region: {err}")))?;
    let layer = shell.create_layer_surface(
        qh,
        surface,
        Layer::Background,
        Some("frame-rust-wallpaper"),
        Some(&output),
    );
    layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
    layer.set_size(0, 0);
    layer.set_exclusive_zone(-1);
    layer.set_keyboard_interactivity(KeyboardInteractivity::None);
    // The compositor copies the empty region; it can be destroyed immediately.
    layer
        .wl_surface()
        .set_input_region(Some(region.wl_region()));
    Ok(layer)
}

impl LayerShellHandler for WaylandState {
    fn closed(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, layer: &LayerSurface) {
        if let Some(shared) = self.window_shared(&layer.wl_surface().id()) {
            shared.request_close();
        }
    }

    fn configure(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        // SCTK acknowledges the configure before calling this handler.
        if let Some(shared) = self.window_shared(&layer.wl_surface().id()) {
            shared.configure_layer(configure.new_size);
        }
    }
}

delegate_layer!(WaylandState);
