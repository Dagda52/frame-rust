pragma Singleton
import QtQuick
import QtWayland.Compositor
import QtWayland.Compositor.XdgShell

// One private display shared by the wallpaper instances in Plasma's QML engine.
WaylandCompositor {
    id: desktop
    socketName: "frame-rust-plasma-" + Date.now() + Math.floor(Math.random() * 1000000)
    property var clientsByTitle: []

    XdgShell {
        onToplevelCreated: (toplevel, xdgSurface) => {
            desktop.clientsByTitle = desktop.clientsByTitle.concat([toplevel])
            xdgSurface.surface.surfaceDestroyed.connect(() => {
                desktop.clientsByTitle = desktop.clientsByTitle.filter(t => t && t !== toplevel)
            })
        }
    }
}
