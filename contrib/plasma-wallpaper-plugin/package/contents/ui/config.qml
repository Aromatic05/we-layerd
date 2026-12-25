import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

Kirigami.FormLayout {
    id: root

    property alias cfg_SocketPath: socketPathField.text

    QQC2.Label {
        Layout.fillWidth: true
        wrapMode: Text.WordWrap
        text: "Wallpapers, playlists, and audio/performance settings are managed by we-layerd / we-gui. Set backend = \"plasma\" in ~/.config/we-layerd/config.toml (or keep auto when this plugin is installed)."
    }

    QQC2.TextField {
        id: socketPathField
        Kirigami.FormData.label: "Bridge socket (optional):"
        placeholderText: "$XDG_RUNTIME_DIR/we-layerd-plasma.sock"
        Layout.fillWidth: true
    }
}
