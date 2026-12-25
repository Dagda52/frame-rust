import QtQuick
import org.kde.plasma.plasmoid

WallpaperItem {
    Loader {
        active: Qt.application.name === "plasmashell"
        source: "Display.qml"
        anchors.fill: parent
    }
}
