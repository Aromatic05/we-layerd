import QtQuick
import org.kde.plasma.plasmoid
import "./plugin" as WePlasma

WallpaperItem {
    id: root

    Rectangle {
        anchors.fill: parent
        color: "#000000"
    }

    WePlasma.WePlasmaSurface {
        id: surface
        anchors.fill: parent
        outputName: Screen.name || ""
        socketPath: root.configuration.SocketPath || ""
    }
}
