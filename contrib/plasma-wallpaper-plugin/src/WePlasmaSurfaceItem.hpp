#pragma once

#include "we_plasma_protocol.h"

#include <QImage>
#include <QPointer>
#include <QQuickItem>
#include <QSocketNotifier>
#include <QString>
#include <QTimer>

#include <atomic>
#include <cstdint>
#include <memory>
#include <mutex>
#include <vector>

class QQuickWindow;
class QSGNode;

struct PendingDmabufFrame {
    WePlasmaFrameDmabuf meta {};
    std::vector<int> fds;

    PendingDmabufFrame() = default;
    PendingDmabufFrame(const PendingDmabufFrame&) = delete;
    PendingDmabufFrame& operator=(const PendingDmabufFrame&) = delete;
    PendingDmabufFrame(PendingDmabufFrame&& other) noexcept;
    PendingDmabufFrame& operator=(PendingDmabufFrame&& other) noexcept;
    ~PendingDmabufFrame();

    void closeFds() noexcept;
};

struct PendingShmFrame {
    uint64_t serial { 0 };
    QImage image;
};

class WePlasmaSurfaceItem : public QQuickItem {
    Q_OBJECT
    Q_PROPERTY(QString outputName READ outputName WRITE setOutputName NOTIFY outputNameChanged)
    Q_PROPERTY(QString socketPath READ socketPath WRITE setSocketPath NOTIFY socketPathChanged)
    Q_PROPERTY(bool connected READ connected NOTIFY connectedChanged)
    Q_PROPERTY(bool interactive READ interactive NOTIFY interactiveChanged)
    Q_PROPERTY(bool usingDmaBuf READ usingDmaBuf NOTIFY usingDmaBufChanged)
    Q_PROPERTY(QString statusText READ statusText NOTIFY statusTextChanged)
    Q_PROPERTY(quint64 presentedFrames READ presentedFrames NOTIFY presentedFramesChanged)

public:
    explicit WePlasmaSurfaceItem(QQuickItem* parent = nullptr);
    ~WePlasmaSurfaceItem() override;

    QString outputName() const;
    void setOutputName(const QString& name);

    QString socketPath() const;
    void setSocketPath(const QString& path);

    bool connected() const;
    bool interactive() const;
    bool usingDmaBuf() const;
    QString statusText() const;
    quint64 presentedFrames() const;

    Q_INVOKABLE void reconnectNow();

Q_SIGNALS:
    void outputNameChanged();
    void socketPathChanged();
    void connectedChanged();
    void interactiveChanged();
    void usingDmaBufChanged();
    void statusTextChanged();
    void presentedFramesChanged();

protected:
    void componentComplete() override;
    QSGNode* updatePaintNode(QSGNode* oldNode, UpdatePaintNodeData* data) override;
    void geometryChange(const QRectF& newGeometry, const QRectF& oldGeometry) override;
    void itemChange(ItemChange change, const ItemChangeData& value) override;
    bool eventFilter(QObject* watched, QEvent* event) override;
    void releaseResources() override;

private Q_SLOTS:
    void tryConnect();
    void onSocketReadable();
    void onWindowChanged(QQuickWindow* window);
    void onFramePresented(quint64 serial, bool usedDmabuf);

private:
    QString resolveSocketPath() const;
    QString resolveEffectiveOutputName() const;
    void computeRenderExtent(uint32_t& outW, uint32_t& outH, uint32_t& outScaleMilli) const;
    void disconnectSocket(const QString& reason);
    void sendHello();
    void sendResizeIfChanged();
    void sendFrameAck(uint64_t serial);
    void sendPointerEvent(WePlasmaPointerEventType type,
                          float x,
                          float y,
                          int32_t buttonOrDx,
                          int32_t extraOrDy);
    void sendPacket(const void* data, size_t size);
    void setStatusText(const QString& text);
    void setConnected(bool value);
    void setInteractive(bool value);
    void setUsingDmaBuf(bool value);
    void attachWindowFilter(QQuickWindow* window);

    struct RenderBridgeState {
        std::mutex mutex;
        std::mutex sendMutex;
        int socketFd { -1 };
        bool hasPendingDmabuf { false };
        PendingDmabufFrame pendingDmabuf;
        bool hasPendingShm { false };
        PendingShmFrame pendingShm;
        bool pendingClear { false };

        uint32_t graphicsApi { WE_PLASMA_API_UNKNOWN };
        bool supportsDmabuf { false };
        bool supportsModifiers { false };
        bool supportsExternalOes { false };
        bool capsProbed { false };
        std::vector<WePlasmaDmabufFormatEntry> dmabufFormats;
        std::atomic<uint64_t> presentedFrames { 0 };
        std::atomic<int> reportedDmabufState { -1 };
    };

    QString m_outputName;
    QString m_socketPath;
    bool m_connected { false };
    bool m_interactive { true };
    bool m_usingDmaBuf { false };
    QString m_statusText;

    int m_socketFd { -1 };
    std::unique_ptr<QSocketNotifier> m_notifier;
    QTimer m_reconnectTimer;
    QPointer<QQuickWindow> m_observedWindow;

    uint32_t m_lastSentWidth { 0 };
    uint32_t m_lastSentHeight { 0 };
    uint32_t m_lastSentScaleMilli { 1000 };
    bool m_sentFormats { false };
    bool m_componentCompleted { false };
    bool m_pointerFocused { false };

    std::shared_ptr<RenderBridgeState> m_bridge;
};
