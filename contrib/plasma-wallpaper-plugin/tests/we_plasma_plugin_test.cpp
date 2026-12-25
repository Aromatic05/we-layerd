#include "we_plasma_protocol.h"

#include <QCoreApplication>
#include <QDir>
#include <QElapsedTimer>
#include <QEventLoop>
#include <QGuiApplication>
#include <QMouseEvent>
#include <QQmlComponent>
#include <QQmlEngine>
#include <QQuickItem>
#include <QQuickView>
#include <QTemporaryDir>
#include <QTimer>

#include <cerrno>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fcntl.h>
#include <poll.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>
#include <vector>

#define REQUIRE(cond)                                                                           \
    do {                                                                                        \
        if (!(cond)) {                                                                          \
            std::fprintf(stderr, "REQUIRE failed at %s:%d: %s\n", __FILE__, __LINE__, #cond);   \
            std::abort();                                                                       \
        }                                                                                       \
    } while (0)

namespace {

bool WaitReadable(int fd, int timeoutMs) {
    pollfd pfd {};
    pfd.fd = fd;
    pfd.events = POLLIN;
    return ::poll(&pfd, 1, timeoutMs) > 0 && (pfd.revents & POLLIN) != 0;
}

bool SendPacketWithFds(int fd, const void* data, size_t size, const std::vector<int>& fds) {
    iovec iov {};
    iov.iov_base = const_cast<void*>(data);
    iov.iov_len = size;

    msghdr msg {};
    msg.msg_iov = &iov;
    msg.msg_iovlen = 1;

    std::vector<uint8_t> control;
    if (!fds.empty()) {
        const size_t fdBytes = fds.size() * sizeof(int);
        control.resize(CMSG_SPACE(fdBytes), 0);
        msg.msg_control = control.data();
        msg.msg_controllen = control.size();
        cmsghdr* cmsg = CMSG_FIRSTHDR(&msg);
        cmsg->cmsg_level = SOL_SOCKET;
        cmsg->cmsg_type = SCM_RIGHTS;
        cmsg->cmsg_len = CMSG_LEN(fdBytes);
        std::memcpy(CMSG_DATA(cmsg), fds.data(), fdBytes);
    }

    return ::sendmsg(fd, &msg, MSG_NOSIGNAL) == static_cast<ssize_t>(size);
}

int CreateFilledShmMemfd(uint32_t width, uint32_t height, uint32_t bgrxPixel, uint32_t& outSize) {
    const uint32_t stride = width * 4;
    outSize = stride * height;
    int fd = ::memfd_create("we-plasma-test-shm", MFD_CLOEXEC);
    REQUIRE(fd >= 0);
    REQUIRE(::ftruncate(fd, static_cast<off_t>(outSize)) == 0);
    void* ptr = ::mmap(nullptr, outSize, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    REQUIRE(ptr != MAP_FAILED);
    auto* pixels = static_cast<uint32_t*>(ptr);
    for (uint32_t i = 0; i < width * height; ++i) {
        pixels[i] = bgrxPixel;
    }
    ::munmap(ptr, outSize);
    return fd;
}

} // namespace

int main(int argc, char** argv) {
    if (argc < 2) {
        std::fprintf(stderr, "usage: we_plasma_plugin_test <staged_kpackage_dir>\n");
        return 2;
    }

    QGuiApplication app(argc, argv);

    QTemporaryDir tempDir;
    REQUIRE(tempDir.isValid());
    const QString sockPath = tempDir.filePath(QStringLiteral("plasma-bridge.sock"));

    int listenFd = ::socket(AF_UNIX, SOCK_SEQPACKET | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
    REQUIRE(listenFd >= 0);
    sockaddr_un addr {};
    addr.sun_family = AF_UNIX;
    const QByteArray sockBytes = QFile::encodeName(sockPath);
    REQUIRE(static_cast<size_t>(sockBytes.size()) < sizeof(addr.sun_path));
    std::memcpy(addr.sun_path, sockBytes.constData(), static_cast<size_t>(sockBytes.size()));
    REQUIRE(::bind(listenFd, reinterpret_cast<const sockaddr*>(&addr), sizeof(addr)) == 0);
    REQUIRE(::listen(listenFd, 4) == 0);

    const QString pluginDir =
        QDir(QString::fromLocal8Bit(argv[1])).filePath(QStringLiteral("contents/ui/plugin"));
    const QString pluginUrl = QUrl::fromLocalFile(pluginDir).toString();
    const QString harnessQml = tempDir.filePath(QStringLiteral("Harness.qml"));
    {
        QFile f(harnessQml);
        REQUIRE(f.open(QIODevice::WriteOnly | QIODevice::Truncate));
        const QByteArray source = QByteArray(
            "import QtQuick\n"
            "import \"" + pluginUrl.toUtf8() + "\" as WePlasma\n"
            "Item {\n"
            "    id: root\n"
            "    width: 320\n"
            "    height: 180\n"
            "    property int desktopClicks: 0\n"
            "    WePlasma.WePlasmaSurface {\n"
            "        id: surface\n"
            "        objectName: \"surface\"\n"
            "        anchors.fill: parent\n"
            "        outputName: \"DP-1\"\n"
            "        socketPath: \"" + sockPath.toUtf8() + "\"\n"
            "    }\n"
            "    MouseArea {\n"
            "        anchors.fill: parent\n"
            "        acceptedButtons: Qt.LeftButton | Qt.RightButton\n"
            "        onPressed: root.desktopClicks += 1\n"
            "    }\n"
            "}\n");
        REQUIRE(f.write(source) == source.size());
    }

    QQuickView view;
    view.setResizeMode(QQuickView::SizeRootObjectToView);
    view.resize(320, 180);
    view.setSource(QUrl::fromLocalFile(harnessQml));
    if (view.status() != QQuickView::Ready) {
        for (const auto& err : view.errors()) {
            std::fprintf(stderr, "QML error: %s\n", qPrintable(err.toString()));
        }
        return 1;
    }
    view.show();

    auto pumpUntil = [&](auto&& predicate, int maxMs) -> bool {
        QElapsedTimer timer;
        timer.start();
        while (timer.elapsed() < maxMs) {
            QCoreApplication::processEvents(QEventLoop::AllEvents, 20);
            if (predicate()) return true;
            ::usleep(5000);
        }
        return predicate();
    };

    // 1. Accept connection from WePlasmaSurface
    int clientFd = -1;
    REQUIRE(pumpUntil([&]() {
        clientFd = ::accept4(listenFd, nullptr, nullptr, SOCK_NONBLOCK | SOCK_CLOEXEC);
        return clientFd >= 0;
    }, 3000));

    // 2. Receive Hello packet and validate output name + protocol magic
    WePlasmaHello hello {};
    REQUIRE(pumpUntil([&]() {
        if (!WaitReadable(clientFd, 10)) return false;
        const ssize_t n = ::recv(clientFd, &hello, sizeof(hello), 0);
        return n == static_cast<ssize_t>(sizeof(hello));
    }, 3000));
    REQUIRE(hello.header.magic == WE_PLASMA_PROTOCOL_MAGIC);
    REQUIRE(hello.header.version == WE_PLASMA_PROTOCOL_VERSION);
    REQUIRE(hello.header.kind == WE_PLASMA_MSG_HELLO);
    REQUIRE(std::strcmp(hello.output_name, "DP-1") == 0);
    REQUIRE(hello.width > 0 && hello.height > 0);

    // 3. Send Welcome (interactive = 1)
    WePlasmaWelcome welcome {};
    welcome.header.magic = WE_PLASMA_PROTOCOL_MAGIC;
    welcome.header.version = WE_PLASMA_PROTOCOL_VERSION;
    welcome.header.kind = WE_PLASMA_MSG_WELCOME;
    welcome.header.payload_size = sizeof(WePlasmaWelcome) - sizeof(WePlasmaHeader);
    welcome.interactive = 1;
    welcome.prefer_dmabuf = 1;
    welcome.allow_shm_fallback = 1;
    welcome.fps = 60;
    REQUIRE(SendPacketWithFds(clientFd, &welcome, sizeof(welcome), {}));

    // 4. Send a real SHM frame via memfd + SCM_RIGHTS and verify FrameAck + presentedFrames
    uint32_t shmSize = 0;
    int shmFd = CreateFilledShmMemfd(64, 64, 0xFF22AA44u, shmSize);
    WePlasmaFrameShm shm {};
    shm.header.magic = WE_PLASMA_PROTOCOL_MAGIC;
    shm.header.version = WE_PLASMA_PROTOCOL_VERSION;
    shm.header.kind = WE_PLASMA_MSG_FRAME_SHM;
    shm.header.payload_size = sizeof(WePlasmaFrameShm) - sizeof(WePlasmaHeader);
    shm.serial = 42;
    shm.pts_ns = 123456;
    shm.width = 64;
    shm.height = 64;
    shm.stride = 64 * 4;
    shm.size = shmSize;
    shm.format = WE_PLASMA_SHM_XRGB8888;
    REQUIRE(SendPacketWithFds(clientFd, &shm, sizeof(shm), { shmFd }));
    ::close(shmFd);

    bool gotAck = false;
    REQUIRE(pumpUntil([&]() {
        alignas(8) uint8_t buf[2048];
        while (WaitReadable(clientFd, 5)) {
            const ssize_t n = ::recv(clientFd, buf, sizeof(buf), 0);
            if (n >= static_cast<ssize_t>(sizeof(WePlasmaHeader))) {
                WePlasmaHeader hdr {};
                std::memcpy(&hdr, buf, sizeof(hdr));
                if (hdr.kind == WE_PLASMA_MSG_FRAME_ACK &&
                    n >= static_cast<ssize_t>(sizeof(WePlasmaFrameAck))) {
                    WePlasmaFrameAck ack {};
                    std::memcpy(&ack, buf, sizeof(ack));
                    if (ack.serial == 42) {
                        gotAck = true;
                        return true;
                    }
                }
            }
        }
        return gotAck;
    }, 3000));

    QObject* rootObj = view.rootObject();
    REQUIRE(rootObj != nullptr);
    QObject* surfaceObj = rootObj->findChild<QObject*>(QStringLiteral("surface"));
    REQUIRE(surfaceObj != nullptr);
    REQUIRE(surfaceObj->property("connected").toBool());
    REQUIRE(surfaceObj->property("presentedFrames").toULongLong() >= 1);

    // 5. Send a right-click mouse event to the window and verify:
    //    (a) Desktop overlay MouseArea STILL receives the click (non-consuming!)
    //    (b) WePlasmaSurface passively forwards PointerDown over the socket!
    QMouseEvent pressEvent(QEvent::MouseButtonPress,
                           QPointF(100.0, 50.0),
                           QPointF(100.0, 50.0),
                           Qt::RightButton,
                           Qt::RightButton,
                           Qt::NoModifier);
    QCoreApplication::sendEvent(&view, &pressEvent);

    bool gotPointerDown = false;
    float pointerDownX = -1.0f;
    float pointerDownY = -1.0f;
    REQUIRE(pumpUntil([&]() {
        alignas(8) uint8_t buf[2048];
        while (WaitReadable(clientFd, 5)) {
            const ssize_t n = ::recv(clientFd, buf, sizeof(buf), 0);
            if (n >= static_cast<ssize_t>(sizeof(WePlasmaPointerEvent))) {
                WePlasmaPointerEvent ev {};
                std::memcpy(&ev, buf, sizeof(ev));
                if (ev.header.kind == WE_PLASMA_MSG_POINTER_EVENT &&
                    ev.event_type == WE_PLASMA_POINTER_DOWN && ev.button_or_dx == 2) {
                    pointerDownX = ev.x;
                    pointerDownY = ev.y;
                    gotPointerDown = true;
                    return true;
                }
            }
        }
        return gotPointerDown;
    }, 2000));
    REQUIRE(gotPointerDown);
    // Coordinates must be normalized to [0.0, 1.0] (100/320 = 0.3125, 50/180 = 0.2778).
    REQUIRE(pointerDownX > 0.30f && pointerDownX < 0.33f);
    REQUIRE(pointerDownY > 0.26f && pointerDownY < 0.29f);
    REQUIRE(rootObj->property("desktopClicks").toInt() == 1);

    ::close(clientFd);
    ::close(listenFd);
    std::printf("we_plasma_plugin_test: ALL CHECKS PASSED (SHM render + FrameAck + passive pointer + non-consuming desktop click)\n");
    return 0;
}
