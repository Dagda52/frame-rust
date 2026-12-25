import QtQuick
import QtWayland.Compositor
import "bridge"

Item {
    id: root
    property string connector: Screen.name
    WaylandOutput {
        id: output
        compositor: Desktop
        window: root.Window.window
        manufacturer: "frame-rust-plasma"
        model: root.connector
        sizeFollowsWindow: true
    }

    Repeater {
        model: Desktop.clientsByTitle
        delegate: WaylandQuickItem {
            required property var modelData
            anchors.fill: parent
            output: output
            inputEventsEnabled: false
            visible: modelData && modelData.title === "frame-rust-wallpaper@" + root.connector
            surface: visible ? modelData.xdgSurface.surface : null
        }
    }
}
