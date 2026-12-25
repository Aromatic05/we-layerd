#include "WePlasmaSurfaceItem.hpp"

#include <QCoreApplication>
#include <QDebug>
#include <QDir>
#include <QEvent>
#include <QGuiApplication>
#include <QHoverEvent>
#include <QMouseEvent>
#include <QOpenGLContext>
#include <QOpenGLFunctions>
#include <QQuickWindow>
#include <QSGSimpleTextureNode>
#include <QSGRendererInterface>
#include <QSGTexture>
#include <QScreen>
#include <QWheelEvent>

#include <algorithm>
#include <cerrno>
#include <cmath>
#include <cstdlib>
#include <cstring>
#include <dlfcn.h>
#include <fcntl.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>
#include <unordered_map>

namespace {

// Standard Khronos EGL/GL extension constants (resolved dynamically at runtime so
// the plugin has zero compile-time EGL/GL linkage or Qt private ABI dependencies).
using EglDisplay = void*;
using EglContext = void*;
using EglImageKhr = void*;
using EglBoolean = unsigned int;
using EglEnum = unsigned int;
using EglInt = int32_t;
using EglUint64Khr = uint64_t;
using EglAttrib = intptr_t;

constexpr EglDisplay kEglNoDisplay = nullptr;
constexpr EglContext kEglNoContext = nullptr;
constexpr EglImageKhr kEglNoImageKhr = nullptr;
constexpr EglEnum kEglLinuxDmaBufExt = 0x3270;
constexpr EglInt kEglNone = 0x3038;
constexpr EglInt kEglWidth = 0x3057;
constexpr EglInt kEglHeight = 0x3056;
constexpr EglInt kEglLinuxDrmFourccExt = 0x3271;
constexpr EglInt kEglDmaBufPlane0FdExt = 0x3272;
constexpr EglInt kEglDmaBufPlane0OffsetExt = 0x3273;
constexpr EglInt kEglDmaBufPlane0PitchExt = 0x3274;
constexpr EglInt kEglDmaBufPlane1FdExt = 0x3275;
constexpr EglInt kEglDmaBufPlane1OffsetExt = 0x3276;
constexpr EglInt kEglDmaBufPlane1PitchExt = 0x3277;
constexpr EglInt kEglDmaBufPlane2FdExt = 0x3278;
constexpr EglInt kEglDmaBufPlane2OffsetExt = 0x3279;
constexpr EglInt kEglDmaBufPlane2PitchExt = 0x327A;
constexpr EglInt kEglDmaBufPlane3FdExt = 0x3440;
constexpr EglInt kEglDmaBufPlane3OffsetExt = 0x3441;
constexpr EglInt kEglDmaBufPlane3PitchExt = 0x3442;
constexpr EglInt kEglDmaBufPlane0ModifierLoExt = 0x3443;
constexpr EglInt kEglDmaBufPlane0ModifierHiExt = 0x3444;
constexpr EglInt kEglDmaBufPlane1ModifierLoExt = 0x3445;
constexpr EglInt kEglDmaBufPlane1ModifierHiExt = 0x3446;
constexpr EglInt kEglDmaBufPlane2ModifierLoExt = 0x3447;
constexpr EglInt kEglDmaBufPlane2ModifierHiExt = 0x3448;
constexpr EglInt kEglDmaBufPlane3ModifierLoExt = 0x3449;
constexpr EglInt kEglDmaBufPlane3ModifierHiExt = 0x344A;
constexpr uint64_t kDrmFormatModInvalid = 0x00ffffffffffffffULL;

constexpr GLenum kGlTextureExternalOes = 0x8D65;

using PfnEglGetCurrentDisplay = EglDisplay (*)();
using PfnEglGetProcAddress = void* (*)(const char*);
using PfnEglQueryString = const char* (*)(EglDisplay, EglInt);
using PfnEglCreateImageKhr = EglImageKhr (*)(EglDisplay, EglContext, EglEnum, void*, const EglInt*);
using PfnEglDestroyImageKhr = EglBoolean (*)(EglDisplay, EglImageKhr);
using PfnEglQueryDmaBufFormatsExt = EglBoolean (*)(EglDisplay, EglInt, EglInt*, EglInt*);
using PfnEglQueryDmaBufModifiersExt =
    EglBoolean (*)(EglDisplay, EglInt, EglInt, EglUint64Khr*, EglBoolean*, EglInt*);
using PfnGlEglImageTargetTexture2dOes = void (*)(GLenum, void*);

constexpr EglInt kEglExtensions = 0x3055;

struct EglDmaBufProcs {
    void* eglHandle { nullptr };
    EglDisplay display { kEglNoDisplay };
    PfnEglGetCurrentDisplay getCurrentDisplay { nullptr };
    PfnEglGetProcAddress getProcAddress { nullptr };
    PfnEglQueryString queryString { nullptr };
    PfnEglCreateImageKhr createImageKhr { nullptr };
    PfnEglDestroyImageKhr destroyImageKhr { nullptr };
    PfnEglQueryDmaBufFormatsExt queryDmaBufFormats { nullptr };
    PfnEglQueryDmaBufModifiersExt queryDmaBufModifiers { nullptr };
    PfnGlEglImageTargetTexture2dOes glEglImageTargetTexture2dOes { nullptr };
    bool supportsDmabuf { false };
    bool supportsModifiers { false };
    bool supportsExternalOes { false };
    bool initialized { false };

    ~EglDmaBufProcs() {
        if (eglHandle) {
            dlclose(eglHandle);
            eglHandle = nullptr;
        }
    }

    static bool hasExtension(const char* list, const char* ext) {
        if (!list || !ext) return false;
        const size_t extLen = std::strlen(ext);
        const char* cursor = list;
        while (*cursor != '\0') {
            while (*cursor == ' ') ++cursor;
            const char* start = cursor;
            while (*cursor != '\0' && *cursor != ' ') ++cursor;
            if (static_cast<size_t>(cursor - start) == extLen &&
                std::memcmp(start, ext, extLen) == 0) {
                return true;
            }
        }
        return false;
    }

    bool init(QOpenGLContext* glCtx) {
        if (initialized) return supportsDmabuf;
        initialized = true;
        if (!glCtx) return false;

        eglHandle = dlopen("libEGL.so.1", RTLD_LAZY | RTLD_LOCAL);
        if (!eglHandle) {
            eglHandle = dlopen("libEGL.so", RTLD_LAZY | RTLD_LOCAL);
        }
        if (!eglHandle) return false;

        getCurrentDisplay =
            reinterpret_cast<PfnEglGetCurrentDisplay>(dlsym(eglHandle, "eglGetCurrentDisplay"));
        getProcAddress =
            reinterpret_cast<PfnEglGetProcAddress>(dlsym(eglHandle, "eglGetProcAddress"));
        queryString =
            reinterpret_cast<PfnEglQueryString>(dlsym(eglHandle, "eglQueryString"));
        if (!getCurrentDisplay || !getProcAddress || !queryString) return false;

        display = getCurrentDisplay();
        if (display == kEglNoDisplay) return false;

        const char* exts = queryString(display, kEglExtensions);
        if (!hasExtension(exts, "EGL_EXT_image_dma_buf_import")) return false;

        createImageKhr =
            reinterpret_cast<PfnEglCreateImageKhr>(getProcAddress("eglCreateImageKHR"));
        destroyImageKhr =
            reinterpret_cast<PfnEglDestroyImageKhr>(getProcAddress("eglDestroyImageKHR"));
        glEglImageTargetTexture2dOes = reinterpret_cast<PfnGlEglImageTargetTexture2dOes>(
            glCtx->getProcAddress("glEGLImageTargetTexture2DOES"));
        if (!glEglImageTargetTexture2dOes) {
            glEglImageTargetTexture2dOes = reinterpret_cast<PfnGlEglImageTargetTexture2dOes>(
                getProcAddress("glEGLImageTargetTexture2DOES"));
        }
        if (!createImageKhr || !destroyImageKhr || !glEglImageTargetTexture2dOes) return false;

        supportsDmabuf = true;
        supportsModifiers = hasExtension(exts, "EGL_EXT_image_dma_buf_import_modifiers");
        if (supportsModifiers) {
            queryDmaBufFormats = reinterpret_cast<PfnEglQueryDmaBufFormatsExt>(
                getProcAddress("eglQueryDmaBufFormatsEXT"));
            queryDmaBufModifiers = reinterpret_cast<PfnEglQueryDmaBufModifiersExt>(
                getProcAddress("eglQueryDmaBufModifiersEXT"));
        }

        auto* funcs = glCtx->functions();
        const char* glExts =
            funcs ? reinterpret_cast<const char*>(funcs->glGetString(GL_EXTENSIONS)) : nullptr;
#if QT_VERSION >= QT_VERSION_CHECK(6, 5, 0)
        supportsExternalOes = glCtx->hasExtension(QByteArrayLiteral("GL_OES_EGL_image_external")) ||
                              hasExtension(glExts, "GL_OES_EGL_image_external");
#else
        Q_UNUSED(glExts);
        supportsExternalOes = false;
#endif
        return true;
    }

    std::vector<WePlasmaDmabufFormatEntry> querySupportedFormats() const {
        std::vector<WePlasmaDmabufFormatEntry> out;
        if (!supportsDmabuf || display == kEglNoDisplay) return out;
        if (!supportsModifiers || !queryDmaBufFormats || !queryDmaBufModifiers) {
            // Advertise common RGB formats with implicit/linear modifier fallback.
            constexpr uint32_t kFallbackFourccs[] = {
                0x34325258u, /* XR24 */
                0x34325241u, /* AR24 */
                0x34324258u, /* XB24 */
                0x34324241u, /* AB24 */
            };
            for (uint32_t fourcc : kFallbackFourccs) {
                out.push_back(WePlasmaDmabufFormatEntry { fourcc, 0, 0 });
                out.push_back(WePlasmaDmabufFormatEntry { fourcc, 0, kDrmFormatModInvalid });
            }
            return out;
        }

        EglInt numFormats = 0;
        if (!queryDmaBufFormats(display, 0, nullptr, &numFormats) || numFormats <= 0) {
            return out;
        }
        std::vector<EglInt> formats(static_cast<size_t>(numFormats));
        if (!queryDmaBufFormats(display, numFormats, formats.data(), &numFormats)) {
            return out;
        }

        // Prioritize the 32-bit RGB/BGR formats that we-renderer exports.
        auto isPreferredFourcc = [](uint32_t f) {
            return f == 0x34325258u /* XR24 */ || f == 0x34325241u /* AR24 */ ||
                   f == 0x34324258u /* XB24 */ || f == 0x34324241u /* AB24 */;
        };

        for (EglInt rawFourcc : formats) {
            const uint32_t fourcc = static_cast<uint32_t>(rawFourcc);
            if (!isPreferredFourcc(fourcc)) continue;
            EglInt numMods = 0;
            if (!queryDmaBufModifiers(display, rawFourcc, 0, nullptr, nullptr, &numMods) ||
                numMods <= 0) {
                if (out.size() < WE_PLASMA_MAX_DMABUF_FORMATS) {
                    out.push_back(WePlasmaDmabufFormatEntry { fourcc, 0, kDrmFormatModInvalid });
                }
                continue;
            }
            std::vector<EglUint64Khr> mods(static_cast<size_t>(numMods));
            std::vector<EglBoolean> externalOnly(static_cast<size_t>(numMods));
            if (!queryDmaBufModifiers(
                    display, rawFourcc, numMods, mods.data(), externalOnly.data(), &numMods)) {
                continue;
            }
            for (EglInt i = 0; i < numMods && out.size() < WE_PLASMA_MAX_DMABUF_FORMATS; ++i) {
                if (externalOnly[static_cast<size_t>(i)] && !supportsExternalOes) {
                    continue;
                }
                out.push_back(
                    WePlasmaDmabufFormatEntry { fourcc, 0, mods[static_cast<size_t>(i)] });
            }
        }
        return out;
    }
};

struct ImportedDmaBufTexture {
    EglImageKhr eglImage { kEglNoImageKhr };
    GLuint glTexture { 0 };
    GLenum glTarget { GL_TEXTURE_2D };
    QSGTexture* qsgTexture { nullptr };
    uint32_t width { 0 };
    uint32_t height { 0 };
    uint32_t fourcc { 0 };
    uint64_t modifier { kDrmFormatModInvalid };
};

class WePlasmaTextureNode final : public QSGSimpleTextureNode {
public:
    explicit WePlasmaTextureNode(QQuickWindow* window) : m_window(window) {
        setFiltering(QSGTexture::Linear);
        setOwnsTexture(false);
        ensurePlaceholderTexture();
    }

    ~WePlasmaTextureNode() override {
        clearImportedDmabufs();
        delete m_shmTexture;
        m_shmTexture = nullptr;
        delete m_placeholderTexture;
        m_placeholderTexture = nullptr;
    }

    void probeCapabilities(WePlasmaSurfaceItem* item,
                           uint32_t& outApi,
                           bool& outDmabuf,
                           bool& outModifiers,
                           bool& outExternalOes,
                           std::vector<WePlasmaDmabufFormatEntry>& outFormats) {
        Q_UNUSED(item);
        outApi = WE_PLASMA_API_UNKNOWN;
        outDmabuf = false;
        outModifiers = false;
        outExternalOes = false;
        outFormats.clear();

        if (!m_window) return;
        const auto* ri = m_window->rendererInterface();
        if (!ri) return;
        switch (ri->graphicsApi()) {
        case QSGRendererInterface::OpenGL:
            outApi = WE_PLASMA_API_OPENGL;
            break;
        case QSGRendererInterface::Vulkan:
            outApi = WE_PLASMA_API_VULKAN;
            break;
        case QSGRendererInterface::Software:
            outApi = WE_PLASMA_API_SOFTWARE;
            break;
        default:
            outApi = WE_PLASMA_API_UNKNOWN;
            break;
        }

        if (outApi == WE_PLASMA_API_OPENGL) {
            if (QOpenGLContext* glCtx = QOpenGLContext::currentContext()) {
                if (m_egl.init(glCtx)) {
                    outDmabuf = m_egl.supportsDmabuf;
                    outModifiers = m_egl.supportsModifiers;
                    outExternalOes = m_egl.supportsExternalOes;
                    outFormats = m_egl.querySupportedFormats();
                }
            }
        }
    }

    void clearAll() {
        clearImportedDmabufs();
        delete m_shmTexture;
        m_shmTexture = nullptr;
        ensurePlaceholderTexture();
        setTexture(m_placeholderTexture);
        markDirty(DirtyMaterial);
    }

    bool applyShmFrame(const QImage& image) {
        if (!m_window || image.isNull()) return false;
        QSGTexture* next = m_window->createTextureFromImage(
            image, QQuickWindow::TextureIsOpaque);
        if (!next) return false;
        setTexture(next);
        delete m_shmTexture;
        m_shmTexture = next;
        markDirty(DirtyMaterial);
        return true;
    }

    bool applyDmabufFrame(const PendingDmabufFrame& frame) {
        if (!m_window) return false;
        QOpenGLContext* glCtx = QOpenGLContext::currentContext();
        if (!glCtx || !m_egl.init(glCtx)) return false;

        const auto& meta = frame.meta;
        if (meta.width == 0 || meta.height == 0) return false;

        if (meta.fds_omitted != 0 && meta.buffer_id != WE_PLASMA_INVALID_BUFFER_ID) {
            auto it = m_dmabufCache.find(meta.buffer_id);
            if (it != m_dmabufCache.end() && it->second.qsgTexture &&
                it->second.width == meta.width && it->second.height == meta.height) {
                setTexture(it->second.qsgTexture);
                setTextureCoordinatesTransform(meta.y_inverted ? MirrorVertically : NoTransform);
                markDirty(DirtyMaterial);
                return true;
            }
            return false;
        }

        if (meta.num_planes == 0 || meta.num_planes > WE_PLASMA_MAX_PLANES ||
            frame.fds.size() < meta.num_planes) {
            return false;
        }

        std::vector<EglInt> attrs;
        attrs.reserve(40);
        attrs.push_back(kEglWidth);
        attrs.push_back(static_cast<EglInt>(meta.width));
        attrs.push_back(kEglHeight);
        attrs.push_back(static_cast<EglInt>(meta.height));
        attrs.push_back(kEglLinuxDrmFourccExt);
        attrs.push_back(static_cast<EglInt>(meta.drm_fourcc));

        constexpr EglInt kPlaneFd[4] = {
            kEglDmaBufPlane0FdExt,
            kEglDmaBufPlane1FdExt,
            kEglDmaBufPlane2FdExt,
            kEglDmaBufPlane3FdExt,
        };
        constexpr EglInt kPlaneOffset[4] = {
            kEglDmaBufPlane0OffsetExt,
            kEglDmaBufPlane1OffsetExt,
            kEglDmaBufPlane2OffsetExt,
            kEglDmaBufPlane3OffsetExt,
        };
        constexpr EglInt kPlanePitch[4] = {
            kEglDmaBufPlane0PitchExt,
            kEglDmaBufPlane1PitchExt,
            kEglDmaBufPlane2PitchExt,
            kEglDmaBufPlane3PitchExt,
        };
        constexpr EglInt kPlaneModLo[4] = {
            kEglDmaBufPlane0ModifierLoExt,
            kEglDmaBufPlane1ModifierLoExt,
            kEglDmaBufPlane2ModifierLoExt,
            kEglDmaBufPlane3ModifierLoExt,
        };
        constexpr EglInt kPlaneModHi[4] = {
            kEglDmaBufPlane0ModifierHiExt,
            kEglDmaBufPlane1ModifierHiExt,
            kEglDmaBufPlane2ModifierHiExt,
            kEglDmaBufPlane3ModifierHiExt,
        };

        const bool sendModifier =
            m_egl.supportsModifiers && meta.drm_modifier != kDrmFormatModInvalid;
        for (uint32_t i = 0; i < meta.num_planes; ++i) {
            attrs.push_back(kPlaneFd[i]);
            attrs.push_back(frame.fds[i]);
            attrs.push_back(kPlaneOffset[i]);
            attrs.push_back(static_cast<EglInt>(meta.plane_offsets[i]));
            attrs.push_back(kPlanePitch[i]);
            attrs.push_back(static_cast<EglInt>(meta.plane_strides[i]));
            if (sendModifier) {
                attrs.push_back(kPlaneModLo[i]);
                attrs.push_back(static_cast<EglInt>(meta.drm_modifier & 0xffffffffULL));
                attrs.push_back(kPlaneModHi[i]);
                attrs.push_back(static_cast<EglInt>((meta.drm_modifier >> 32) & 0xffffffffULL));
            }
        }
        attrs.push_back(kEglNone);

        EglImageKhr eglImage = m_egl.createImageKhr(
            m_egl.display, kEglNoContext, kEglLinuxDmaBufExt, nullptr, attrs.data());
        if (eglImage == kEglNoImageKhr) {
            return false;
        }

        auto* funcs = glCtx->functions();
        GLuint texId = 0;
        funcs->glGenTextures(1, &texId);
        if (texId == 0) {
            m_egl.destroyImageKhr(m_egl.display, eglImage);
            return false;
        }

        const bool useExternal = m_egl.supportsExternalOes &&
                                 meta.drm_modifier != 0 &&
                                 meta.drm_modifier != kDrmFormatModInvalid;
        const GLenum target = useExternal ? kGlTextureExternalOes : GL_TEXTURE_2D;

        funcs->glBindTexture(target, texId);
        funcs->glTexParameteri(target, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
        funcs->glTexParameteri(target, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
        funcs->glTexParameteri(target, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        funcs->glTexParameteri(target, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
        m_egl.glEglImageTargetTexture2dOes(target, eglImage);
        funcs->glBindTexture(target, 0);

        const QSize texSize(static_cast<int>(meta.width), static_cast<int>(meta.height));
#if QT_VERSION >= QT_VERSION_CHECK(6, 5, 0)
        QSGTexture* qsg = useExternal
            ? QNativeInterface::QSGOpenGLTexture::fromNativeExternalOES(
                  texId, m_window, texSize, QQuickWindow::TextureIsOpaque)
            : QNativeInterface::QSGOpenGLTexture::fromNative(
                  texId, m_window, texSize, QQuickWindow::TextureIsOpaque);
#else
        QSGTexture* qsg = QNativeInterface::QSGOpenGLTexture::fromNative(
            texId, m_window, texSize, QQuickWindow::TextureIsOpaque);
#endif
        if (!qsg) {
            funcs->glDeleteTextures(1, &texId);
            m_egl.destroyImageKhr(m_egl.display, eglImage);
            return false;
        }

        ImportedDmaBufTexture imported;
        imported.eglImage = eglImage;
        imported.glTexture = texId;
        imported.glTarget = target;
        imported.qsgTexture = qsg;
        imported.width = meta.width;
        imported.height = meta.height;
        imported.fourcc = meta.drm_fourcc;
        imported.modifier = meta.drm_modifier;

        // Cache keyed by buffer_id (0, 1, 2, ... or WE_PLASMA_INVALID_BUFFER_ID for unkeyed frames).
        const uint32_t cacheKey = meta.buffer_id;
        auto existing = m_dmabufCache.find(cacheKey);
        if (existing != m_dmabufCache.end()) {
            // Switch active texture before destroying the previous entry.
            setTexture(qsg);
            destroyImportedEntry(existing->second);
            existing->second = imported;
        } else {
            // Bound cache size in case buffer_ids rotate on reconfigure.
            if (m_dmabufCache.size() >= 8) {
                setTexture(qsg);
                clearImportedDmabufs();
            }
            m_dmabufCache.emplace(cacheKey, imported);
            setTexture(qsg);
        }

        setTextureCoordinatesTransform(meta.y_inverted ? MirrorVertically : NoTransform);
        markDirty(DirtyMaterial);
        return true;
    }

private:
    void ensurePlaceholderTexture() {
        if (m_placeholderTexture || !m_window) return;
        QImage blank(1, 1, QImage::Format_RGB32);
        blank.fill(Qt::black);
        m_placeholderTexture =
            m_window->createTextureFromImage(blank, QQuickWindow::TextureIsOpaque);
        if (m_placeholderTexture) {
            setTexture(m_placeholderTexture);
        }
    }

    void destroyImportedEntry(ImportedDmaBufTexture& entry) {
        delete entry.qsgTexture;
        entry.qsgTexture = nullptr;
        if (entry.glTexture != 0) {
            if (QOpenGLContext* glCtx = QOpenGLContext::currentContext()) {
                glCtx->functions()->glDeleteTextures(1, &entry.glTexture);
            }
            entry.glTexture = 0;
        }
        if (entry.eglImage != kEglNoImageKhr && m_egl.destroyImageKhr &&
            m_egl.display != kEglNoDisplay) {
            m_egl.destroyImageKhr(m_egl.display, entry.eglImage);
            entry.eglImage = kEglNoImageKhr;
        }
    }

    void clearImportedDmabufs() {
        for (auto& [key, entry] : m_dmabufCache) {
            destroyImportedEntry(entry);
        }
        m_dmabufCache.clear();
    }

    QQuickWindow* m_window { nullptr };
    EglDmaBufProcs m_egl;
    QSGTexture* m_placeholderTexture { nullptr };
    QSGTexture* m_shmTexture { nullptr };
    std::unordered_map<uint32_t, ImportedDmaBufTexture> m_dmabufCache;
};

int mapQtMouseButton(Qt::MouseButton button) {
    switch (button) {
    case Qt::LeftButton:
        return 0;
    case Qt::MiddleButton:
        return 1;
    case Qt::RightButton:
        return 2;
    default:
        return -1;
    }
}

} // namespace

PendingDmabufFrame::PendingDmabufFrame(PendingDmabufFrame&& other) noexcept
    : meta(other.meta), fds(std::move(other.fds)) {
    other.fds.clear();
}

PendingDmabufFrame& PendingDmabufFrame::operator=(PendingDmabufFrame&& other) noexcept {
    if (this != &other) {
        closeFds();
        meta = other.meta;
        fds = std::move(other.fds);
        other.fds.clear();
    }
    return *this;
}

PendingDmabufFrame::~PendingDmabufFrame() {
    closeFds();
}

void PendingDmabufFrame::closeFds() noexcept {
    for (int fd : fds) {
        if (fd >= 0) ::close(fd);
    }
    fds.clear();
}

WePlasmaSurfaceItem::WePlasmaSurfaceItem(QQuickItem* parent)
    : QQuickItem(parent),
      m_statusText(QStringLiteral("Waiting for we-layerd")),
      m_bridge(std::make_shared<RenderBridgeState>()) {
    setFlag(ItemHasContents, true);
    setAcceptedMouseButtons(Qt::NoButton);

    connect(this, &QQuickItem::windowChanged, this, &WePlasmaSurfaceItem::onWindowChanged);

    m_reconnectTimer.setInterval(500);
    connect(&m_reconnectTimer, &QTimer::timeout, this, &WePlasmaSurfaceItem::tryConnect);
}

void WePlasmaSurfaceItem::componentComplete() {
    QQuickItem::componentComplete();
    m_componentCompleted = true;
    attachWindowFilter(window());
    m_reconnectTimer.start();
    update();
    tryConnect();
}

WePlasmaSurfaceItem::~WePlasmaSurfaceItem() {
    if (m_observedWindow) {
        m_observedWindow->removeEventFilter(this);
    }
    disconnectSocket(QStringLiteral("Shutting down"));
}

QString WePlasmaSurfaceItem::outputName() const {
    return m_outputName;
}

void WePlasmaSurfaceItem::setOutputName(const QString& name) {
    if (m_outputName == name) return;
    m_outputName = name;
    Q_EMIT outputNameChanged();
    if (m_componentCompleted && m_connected) {
        sendHello();
    }
}

QString WePlasmaSurfaceItem::socketPath() const {
    return m_socketPath;
}

void WePlasmaSurfaceItem::setSocketPath(const QString& path) {
    if (m_socketPath == path) return;
    m_socketPath = path;
    Q_EMIT socketPathChanged();
    if (m_componentCompleted) {
        reconnectNow();
    }
}

bool WePlasmaSurfaceItem::connected() const {
    return m_connected;
}

bool WePlasmaSurfaceItem::interactive() const {
    return m_interactive;
}

bool WePlasmaSurfaceItem::usingDmaBuf() const {
    return m_usingDmaBuf;
}

QString WePlasmaSurfaceItem::statusText() const {
    return m_statusText;
}

quint64 WePlasmaSurfaceItem::presentedFrames() const {
    return m_presentedFrames;
}

void WePlasmaSurfaceItem::reconnectNow() {
    disconnectSocket(QStringLiteral("Reconnecting"));
    tryConnect();
}

QString WePlasmaSurfaceItem::resolveSocketPath() const {
    if (!m_socketPath.trimmed().isEmpty()) {
        return m_socketPath.trimmed();
    }
    const QByteArray envOverride = qgetenv("WE_LAYERD_PLASMA_SOCKET");
    if (!envOverride.isEmpty()) {
        return QString::fromUtf8(envOverride);
    }
    const QByteArray runtimeDir = qgetenv("XDG_RUNTIME_DIR");
    if (!runtimeDir.isEmpty()) {
        return QDir(QString::fromUtf8(runtimeDir))
            .filePath(QStringLiteral("we-layerd-plasma.sock"));
    }
    return QStringLiteral("/tmp/we-layerd-plasma.sock");
}

QString WePlasmaSurfaceItem::resolveEffectiveOutputName() const {
    if (!m_outputName.trimmed().isEmpty()) {
        return m_outputName.trimmed();
    }
    if (window() && window()->screen() && !window()->screen()->name().isEmpty()) {
        return window()->screen()->name();
    }
    return QStringLiteral("plasma-default");
}

void WePlasmaSurfaceItem::computeRenderExtent(uint32_t& outW,
                                              uint32_t& outH,
                                              uint32_t& outScaleMilli) const {
    const qreal dpr = window() ? window()->effectiveDevicePixelRatio() : 1.0;
    uint32_t renderW = std::max<uint32_t>(1, static_cast<uint32_t>(std::lround(width() * dpr)));
    uint32_t renderH = std::max<uint32_t>(1, static_cast<uint32_t>(std::lround(height() * dpr)));

    if (window() && window()->screen()) {
        const QSize logicalScreen = window()->screen()->size();
        const uint32_t screenPhysW =
            std::max<uint32_t>(1, static_cast<uint32_t>(std::lround(logicalScreen.width() * dpr)));
        const uint32_t screenPhysH =
            std::max<uint32_t>(1, static_cast<uint32_t>(std::lround(logicalScreen.height() * dpr)));
        if (std::abs(static_cast<int>(renderW) - static_cast<int>(screenPhysW)) <= 2) {
            renderW = screenPhysW;
        }
        if (std::abs(static_cast<int>(renderH) - static_cast<int>(screenPhysH)) <= 2) {
            renderH = screenPhysH;
        }
    }

    // Snap off-by-1 odd rounding artifacts under fractional scaling (e.g. 1707x1067 @ 1.5x ->
    // 2561x1601) back to even physical dimensions (2560x1600).
    if (std::abs(dpr - std::round(dpr)) > 1e-3) {
        if (renderW > 1 && (renderW & 1u) != 0) --renderW;
        if (renderH > 1 && (renderH & 1u) != 0) --renderH;
    }

    outW = renderW;
    outH = renderH;
    outScaleMilli = std::max<uint32_t>(250, static_cast<uint32_t>(std::lround(dpr * 1000.0)));
}

void WePlasmaSurfaceItem::onWindowChanged(QQuickWindow* win) {
    attachWindowFilter(win);
    if (win) {
        update();
    }
}

void WePlasmaSurfaceItem::attachWindowFilter(QQuickWindow* win) {
    if (m_observedWindow == win) return;
    if (m_observedWindow) {
        m_observedWindow->removeEventFilter(this);
    }
    m_observedWindow = win;
    if (m_observedWindow) {
        m_observedWindow->installEventFilter(this);
    }
}

void WePlasmaSurfaceItem::itemChange(ItemChange change, const ItemChangeData& value) {
    QQuickItem::itemChange(change, value);
    if (change == ItemDevicePixelRatioHasChanged) {
        sendResizeIfChanged();
    }
}

void WePlasmaSurfaceItem::geometryChange(const QRectF& newGeometry, const QRectF& oldGeometry) {
    QQuickItem::geometryChange(newGeometry, oldGeometry);
    if (newGeometry.size() != oldGeometry.size()) {
        sendResizeIfChanged();
        update();
    }
}

bool WePlasmaSurfaceItem::eventFilter(QObject* watched, QEvent* event) {
    // Passive observer ONLY: always return false so Plasma desktop icons, right-click
    // context menus, widgets, and drag selection keep working completely untouched.
    if (watched != m_observedWindow || !m_connected || !m_interactive || !isVisible()) {
        return false;
    }

    // we-renderer expects normalized [0.0, 1.0] coordinates for both Scene and Web wallpapers.
    auto toNormalizedCoords = [this](const QPointF& scenePos, float& outX, float& outY) -> bool {
        const QPointF local = mapFromScene(scenePos);
        const qreal w = width();
        const qreal h = height();
        if (w <= 0.0 || h <= 0.0) return false;
        if (local.x() < 0.0 || local.y() < 0.0 || local.x() > w || local.y() > h) {
            return false;
        }
        outX = static_cast<float>(std::clamp(local.x() / w, 0.0, 1.0));
        outY = static_cast<float>(std::clamp(local.y() / h, 0.0, 1.0));
        return true;
    };

    auto ensurePointerFocus = [this]() {
        if (!m_pointerFocused) {
            m_pointerFocused = true;
            sendPointerEvent(WE_PLASMA_POINTER_FOCUS, 0.0f, 0.0f, 1, 0);
        }
    };

    switch (event->type()) {
    case QEvent::MouseMove: {
        const auto* me = static_cast<const QMouseEvent*>(event);
        float x = 0.0f;
        float y = 0.0f;
        if (toNormalizedCoords(me->scenePosition(), x, y)) {
            ensurePointerFocus();
            sendPointerEvent(WE_PLASMA_POINTER_MOVE, x, y, 0, 0);
        }
        break;
    }
    case QEvent::HoverMove: {
        const auto* he = static_cast<const QHoverEvent*>(event);
        float x = 0.0f;
        float y = 0.0f;
        if (toNormalizedCoords(he->scenePosition(), x, y)) {
            ensurePointerFocus();
            sendPointerEvent(WE_PLASMA_POINTER_MOVE, x, y, 0, 0);
        }
        break;
    }
    case QEvent::Leave: {
        if (m_pointerFocused) {
            m_pointerFocused = false;
            sendPointerEvent(WE_PLASMA_POINTER_FOCUS, 0.0f, 0.0f, 0, 0);
        }
        break;
    }
    case QEvent::MouseButtonPress: {
        const auto* me = static_cast<const QMouseEvent*>(event);
        const int button = mapQtMouseButton(me->button());
        float x = 0.0f;
        float y = 0.0f;
        if (button >= 0 && toNormalizedCoords(me->scenePosition(), x, y)) {
            ensurePointerFocus();
            sendPointerEvent(WE_PLASMA_POINTER_DOWN, x, y, button, 0);
        }
        break;
    }
    case QEvent::MouseButtonRelease: {
        const auto* me = static_cast<const QMouseEvent*>(event);
        const int button = mapQtMouseButton(me->button());
        float x = 0.0f;
        float y = 0.0f;
        if (button >= 0 && toNormalizedCoords(me->scenePosition(), x, y)) {
            sendPointerEvent(WE_PLASMA_POINTER_UP, x, y, button, 0);
        }
        break;
    }
    case QEvent::Wheel: {
        const auto* we = static_cast<const QWheelEvent*>(event);
        float x = 0.0f;
        float y = 0.0f;
        if (toNormalizedCoords(we->scenePosition(), x, y)) {
            ensurePointerFocus();
            const QPoint delta = we->angleDelta();
            sendPointerEvent(WE_PLASMA_POINTER_WHEEL, x, y, delta.x(), delta.y());
        }
        break;
    }
    default:
        break;
    }

    return false;
}

void WePlasmaSurfaceItem::releaseResources() {
    std::lock_guard<std::mutex> lock(m_bridge->mutex);
    m_bridge->pendingDmabuf.closeFds();
    m_bridge->hasPendingDmabuf = false;
    m_bridge->hasPendingShm = false;
    m_bridge->pendingClear = true;
}

void WePlasmaSurfaceItem::tryConnect() {
    if (m_socketFd >= 0 || !m_componentCompleted) return;
    if (width() <= 0.0 || height() <= 0.0) return;
    {
        std::lock_guard<std::mutex> lock(m_bridge->mutex);
        if (!m_bridge->capsProbed) return;
    }

    const QString path = resolveSocketPath();
    const QByteArray pathBytes = QFile::encodeName(path);
    if (pathBytes.isEmpty() || static_cast<size_t>(pathBytes.size()) >= sizeof(sockaddr_un::sun_path)) {
        setStatusText(QStringLiteral("Invalid Plasma bridge socket path"));
        return;
    }

    int fd = ::socket(AF_UNIX, SOCK_SEQPACKET | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
    if (fd < 0) {
        setStatusText(QStringLiteral("Failed to create bridge socket"));
        return;
    }

    sockaddr_un addr {};
    addr.sun_family = AF_UNIX;
    std::memcpy(addr.sun_path, pathBytes.constData(), static_cast<size_t>(pathBytes.size()));

    if (::connect(fd, reinterpret_cast<const sockaddr*>(&addr), sizeof(addr)) != 0) {
        ::close(fd);
        setStatusText(QStringLiteral("Waiting for we-layerd daemon"));
        return;
    }

    m_socketFd = fd;
    {
        std::lock_guard<std::mutex> sendLock(m_bridge->sendMutex);
        m_bridge->socketFd = fd;
    }
    m_sentFormats = false;
    m_pointerFocused = false;
    m_notifier = std::make_unique<QSocketNotifier>(m_socketFd, QSocketNotifier::Read, this);
    connect(m_notifier.get(),
            &QSocketNotifier::activated,
            this,
            &WePlasmaSurfaceItem::onSocketReadable);

    setConnected(true);
    setStatusText(QStringLiteral("Connected to we-layerd"));
    sendHello();
}

void WePlasmaSurfaceItem::disconnectSocket(const QString& reason) {
    m_notifier.reset();
    {
        std::lock_guard<std::mutex> sendLock(m_bridge->sendMutex);
        m_bridge->socketFd = -1;
        if (m_socketFd >= 0) {
            ::close(m_socketFd);
            m_socketFd = -1;
        }
    }
    m_sentFormats = false;
    m_pointerFocused = false;
    m_lastSentWidth = 0;
    m_lastSentHeight = 0;
    setConnected(false);
    setUsingDmaBuf(false);
    setStatusText(reason);
}

void WePlasmaSurfaceItem::sendPacket(const void* data, size_t size) {
    bool failed = false;
    {
        std::lock_guard<std::mutex> sendLock(m_bridge->sendMutex);
        if (m_bridge->socketFd < 0) return;
        const ssize_t sent = ::send(m_bridge->socketFd, data, size, MSG_NOSIGNAL);
        if (sent < 0 && errno != EAGAIN && errno != EWOULDBLOCK) {
            failed = true;
        }
    }
    if (failed) {
        disconnectSocket(QStringLiteral("Disconnected from we-layerd"));
    }
}

void WePlasmaSurfaceItem::sendHello() {
    if (m_socketFd < 0) return;

    uint32_t renderW = 1;
    uint32_t renderH = 1;
    uint32_t scaleMilli = 1000;
    computeRenderExtent(renderW, renderH, scaleMilli);

    uint32_t api = WE_PLASMA_API_UNKNOWN;
    bool supportsDmabuf = false;
    bool supportsModifiers = false;
    bool supportsExternalOes = false;
    std::vector<WePlasmaDmabufFormatEntry> formats;
    {
        std::lock_guard<std::mutex> lock(m_bridge->mutex);
        api = m_bridge->graphicsApi;
        supportsDmabuf = m_bridge->supportsDmabuf;
        supportsModifiers = m_bridge->supportsModifiers;
        supportsExternalOes = m_bridge->supportsExternalOes;
        formats = m_bridge->dmabufFormats;
    }

    WePlasmaHello hello {};
    hello.header.magic = WE_PLASMA_PROTOCOL_MAGIC;
    hello.header.version = WE_PLASMA_PROTOCOL_VERSION;
    hello.header.kind = WE_PLASMA_MSG_HELLO;
    hello.header.payload_size = sizeof(WePlasmaHello) - sizeof(WePlasmaHeader);
    hello.width = renderW;
    hello.height = renderH;
    hello.scale_milli = scaleMilli;
    hello.graphics_api = api;
    hello.supports_dmabuf = supportsDmabuf ? 1u : 0u;
    hello.supports_modifiers = supportsModifiers ? 1u : 0u;
    hello.supports_external_oes = supportsExternalOes ? 1u : 0u;

    const QByteArray nameBytes = resolveEffectiveOutputName().toUtf8();
    const size_t copyLen =
        std::min<size_t>(static_cast<size_t>(nameBytes.size()), WE_PLASMA_MAX_OUTPUT_NAME - 1);
    std::memcpy(hello.output_name, nameBytes.constData(), copyLen);
    hello.output_name[copyLen] = '\0';

    m_lastSentWidth = renderW;
    m_lastSentHeight = renderH;
    m_lastSentScaleMilli = scaleMilli;

    sendPacket(&hello, sizeof(hello));

    if (!formats.empty() && !m_sentFormats) {
        WePlasmaDmabufFormats msg {};
        msg.header.magic = WE_PLASMA_PROTOCOL_MAGIC;
        msg.header.version = WE_PLASMA_PROTOCOL_VERSION;
        msg.header.kind = WE_PLASMA_MSG_DMABUF_FORMATS;
        const size_t count = std::min<size_t>(formats.size(), WE_PLASMA_MAX_DMABUF_FORMATS);
        msg.count = static_cast<uint32_t>(count);
        for (size_t i = 0; i < count; ++i) {
            msg.entries[i] = formats[i];
        }
        const size_t packetBytes =
            offsetof(WePlasmaDmabufFormats, entries) + count * sizeof(WePlasmaDmabufFormatEntry);
        msg.header.payload_size = static_cast<uint32_t>(packetBytes - sizeof(WePlasmaHeader));
        sendPacket(&msg, packetBytes);
        m_sentFormats = true;
    }
}

void WePlasmaSurfaceItem::sendResizeIfChanged() {
    if (m_socketFd < 0) return;
    uint32_t renderW = 1;
    uint32_t renderH = 1;
    uint32_t scaleMilli = 1000;
    computeRenderExtent(renderW, renderH, scaleMilli);
    if (renderW == m_lastSentWidth && renderH == m_lastSentHeight &&
        scaleMilli == m_lastSentScaleMilli) {
        return;
    }
    m_lastSentWidth = renderW;
    m_lastSentHeight = renderH;
    m_lastSentScaleMilli = scaleMilli;

    WePlasmaResize resize {};
    resize.header.magic = WE_PLASMA_PROTOCOL_MAGIC;
    resize.header.version = WE_PLASMA_PROTOCOL_VERSION;
    resize.header.kind = WE_PLASMA_MSG_RESIZE;
    resize.header.payload_size = sizeof(WePlasmaResize) - sizeof(WePlasmaHeader);
    resize.width = renderW;
    resize.height = renderH;
    resize.scale_milli = scaleMilli;
    sendPacket(&resize, sizeof(resize));
}

void WePlasmaSurfaceItem::sendFrameAck(uint64_t serial) {
    if (m_socketFd < 0) return;
    WePlasmaFrameAck ack {};
    ack.header.magic = WE_PLASMA_PROTOCOL_MAGIC;
    ack.header.version = WE_PLASMA_PROTOCOL_VERSION;
    ack.header.kind = WE_PLASMA_MSG_FRAME_ACK;
    ack.header.payload_size = sizeof(WePlasmaFrameAck) - sizeof(WePlasmaHeader);
    ack.serial = serial;
    sendPacket(&ack, sizeof(ack));
}

void WePlasmaSurfaceItem::sendPointerEvent(WePlasmaPointerEventType type,
                                           float x,
                                           float y,
                                           int32_t buttonOrDx,
                                           int32_t extraOrDy) {
    if (m_socketFd < 0) return;
    WePlasmaPointerEvent ev {};
    ev.header.magic = WE_PLASMA_PROTOCOL_MAGIC;
    ev.header.version = WE_PLASMA_PROTOCOL_VERSION;
    ev.header.kind = WE_PLASMA_MSG_POINTER_EVENT;
    ev.header.payload_size = sizeof(WePlasmaPointerEvent) - sizeof(WePlasmaHeader);
    ev.event_type = static_cast<uint32_t>(type);
    ev.x = x;
    ev.y = y;
    ev.button_or_dx = buttonOrDx;
    ev.extra_or_dy = extraOrDy;
    sendPacket(&ev, sizeof(ev));
}

void WePlasmaSurfaceItem::onSocketReadable() {
    while (m_socketFd >= 0) {
        alignas(8) uint8_t buffer[4096];
        alignas(cmsghdr) uint8_t control[CMSG_SPACE(sizeof(int) * WE_PLASMA_MAX_PLANES)];

        iovec iov {};
        iov.iov_base = buffer;
        iov.iov_len = sizeof(buffer);

        msghdr msg {};
        msg.msg_iov = &iov;
        msg.msg_iovlen = 1;
        msg.msg_control = control;
        msg.msg_controllen = sizeof(control);

        const ssize_t n = ::recvmsg(m_socketFd, &msg, MSG_CMSG_CLOEXEC | MSG_DONTWAIT);
        if (n < 0) {
            if (errno == EAGAIN || errno == EWOULDBLOCK) return;
            disconnectSocket(QStringLiteral("Bridge read error"));
            return;
        }
        if (n == 0) {
            disconnectSocket(QStringLiteral("we-layerd disconnected"));
            return;
        }

        std::vector<int> fds;
        for (cmsghdr* cmsg = CMSG_FIRSTHDR(&msg); cmsg != nullptr;
             cmsg = CMSG_NXTHDR(&msg, cmsg)) {
            if (cmsg->cmsg_level == SOL_SOCKET && cmsg->cmsg_type == SCM_RIGHTS) {
                const size_t dataLen = cmsg->cmsg_len - CMSG_LEN(0);
                const size_t fdCount = dataLen / sizeof(int);
                const auto* rawFds = reinterpret_cast<const int*>(CMSG_DATA(cmsg));
                for (size_t i = 0; i < fdCount; ++i) {
                    fds.push_back(rawFds[i]);
                }
            }
        }

        auto closeUnusedFds = [&fds]() {
            for (int fd : fds) {
                if (fd >= 0) ::close(fd);
            }
            fds.clear();
        };

        if (static_cast<size_t>(n) < sizeof(WePlasmaHeader)) {
            closeUnusedFds();
            continue;
        }

        WePlasmaHeader hdr {};
        std::memcpy(&hdr, buffer, sizeof(hdr));
        if (hdr.magic != WE_PLASMA_PROTOCOL_MAGIC || hdr.version != WE_PLASMA_PROTOCOL_VERSION) {
            closeUnusedFds();
            continue;
        }

        switch (hdr.kind) {
        case WE_PLASMA_MSG_WELCOME: {
            closeUnusedFds();
            if (static_cast<size_t>(n) >= sizeof(WePlasmaWelcome)) {
                WePlasmaWelcome welcome {};
                std::memcpy(&welcome, buffer, sizeof(welcome));
                setInteractive(welcome.interactive != 0);
                setStatusText(QStringLiteral("Streaming from we-layerd"));
            }
            break;
        }
        case WE_PLASMA_MSG_FRAME_DMABUF: {
            if (static_cast<size_t>(n) < sizeof(WePlasmaFrameDmabuf)) {
                closeUnusedFds();
                break;
            }
            PendingDmabufFrame pending;
            std::memcpy(&pending.meta, buffer, sizeof(WePlasmaFrameDmabuf));
            pending.fds = std::move(fds);
            fds.clear();
            uint64_t supersededSerial = 0;
            {
                std::lock_guard<std::mutex> lock(m_bridge->mutex);
                if (m_bridge->hasPendingDmabuf) {
                    supersededSerial = m_bridge->pendingDmabuf.meta.serial;
                }
                m_bridge->pendingDmabuf = std::move(pending);
                m_bridge->hasPendingDmabuf = true;
            }
            if (supersededSerial != 0) {
                sendFrameAck(supersededSerial);
            }
            update();
            break;
        }
        case WE_PLASMA_MSG_FRAME_SHM: {
            if (static_cast<size_t>(n) < sizeof(WePlasmaFrameShm) || fds.empty()) {
                closeUnusedFds();
                break;
            }
            WePlasmaFrameShm shm {};
            std::memcpy(&shm, buffer, sizeof(shm));
            const int shmFd = fds[0];
            QImage copied;
            if (shm.width > 0 && shm.height > 0 && shm.stride >= shm.width * 4 &&
                shm.size >= static_cast<uint64_t>(shm.stride) * shm.height) {
                void* mapped = ::mmap(nullptr, shm.size, PROT_READ, MAP_SHARED, shmFd, 0);
                if (mapped != MAP_FAILED) {
                    const QImage::Format fmt = shm.format == WE_PLASMA_SHM_ARGB8888
                        ? QImage::Format_ARGB32_Premultiplied
                        : QImage::Format_RGB32;
                    QImage view(static_cast<const uchar*>(mapped),
                                static_cast<int>(shm.width),
                                static_cast<int>(shm.height),
                                static_cast<int>(shm.stride),
                                fmt);
                    copied = view.copy();
                    ::munmap(mapped, shm.size);
                }
            }
            closeUnusedFds();
            if (!copied.isNull()) {
                uint64_t supersededSerial = 0;
                {
                    std::lock_guard<std::mutex> lock(m_bridge->mutex);
                    if (m_bridge->hasPendingShm) {
                        supersededSerial = m_bridge->pendingShm.serial;
                    }
                    m_bridge->pendingShm.serial = shm.serial;
                    m_bridge->pendingShm.image = std::move(copied);
                    m_bridge->hasPendingShm = true;
                }
                if (supersededSerial != 0) {
                    sendFrameAck(supersededSerial);
                }
                update();
            } else {
                sendFrameAck(shm.serial);
            }
            break;
        }
        case WE_PLASMA_MSG_CLEAR: {
            closeUnusedFds();
            {
                std::lock_guard<std::mutex> lock(m_bridge->mutex);
                m_bridge->pendingDmabuf.closeFds();
                m_bridge->hasPendingDmabuf = false;
                m_bridge->hasPendingShm = false;
                m_bridge->pendingClear = true;
            }
            update();
            break;
        }
        default:
            closeUnusedFds();
            break;
        }
    }
}

QSGNode* WePlasmaSurfaceItem::updatePaintNode(QSGNode* oldNode, UpdatePaintNodeData*) {
    auto* node = static_cast<WePlasmaTextureNode*>(oldNode);
    if (!node) {
        node = new WePlasmaTextureNode(window());
    }

    bool shouldSendCapsHello = false;
    bool clearRequested = false;
    bool hasDmabuf = false;
    PendingDmabufFrame dmabuf;
    bool hasShm = false;
    PendingShmFrame shm;

    {
        std::lock_guard<std::mutex> lock(m_bridge->mutex);
        if (!m_bridge->capsProbed) {
            node->probeCapabilities(this,
                                    m_bridge->graphicsApi,
                                    m_bridge->supportsDmabuf,
                                    m_bridge->supportsModifiers,
                                    m_bridge->supportsExternalOes,
                                    m_bridge->dmabufFormats);
            m_bridge->capsProbed = true;
            shouldSendCapsHello = true;
        }
        clearRequested = m_bridge->pendingClear;
        m_bridge->pendingClear = false;
        if (m_bridge->hasPendingDmabuf) {
            dmabuf = std::move(m_bridge->pendingDmabuf);
            m_bridge->hasPendingDmabuf = false;
            hasDmabuf = true;
        }
        if (m_bridge->hasPendingShm) {
            shm = std::move(m_bridge->pendingShm);
            m_bridge->hasPendingShm = false;
            hasShm = true;
        }
    }

    if (shouldSendCapsHello) {
        QMetaObject::invokeMethod(
            this,
            [this]() {
                if (m_connected) {
                    sendHello();
                } else {
                    tryConnect();
                }
            },
            Qt::QueuedConnection);
    }

    if (clearRequested) {
        node->clearAll();
    }

    auto sendAckImmediate = [bridge = m_bridge](uint64_t serial) {
        WePlasmaFrameAck ack {};
        ack.header.magic = WE_PLASMA_PROTOCOL_MAGIC;
        ack.header.version = WE_PLASMA_PROTOCOL_VERSION;
        ack.header.kind = WE_PLASMA_MSG_FRAME_ACK;
        ack.header.payload_size = sizeof(WePlasmaFrameAck) - sizeof(WePlasmaHeader);
        ack.serial = serial;
        std::lock_guard<std::mutex> sendLock(bridge->sendMutex);
        if (bridge->socketFd >= 0) {
            (void)::send(bridge->socketFd, &ack, sizeof(ack), MSG_NOSIGNAL);
        }
    };

    if (hasDmabuf) {
        const uint64_t serial = dmabuf.meta.serial;
        const bool ok = node->applyDmabufFrame(dmabuf);
        dmabuf.closeFds();
        // Ack directly from the render thread to avoid an extra GUI-thread QueuedConnection hop.
        sendAckImmediate(serial);
        if (ok) {
            QMetaObject::invokeMethod(
                this,
                [this, serial]() { onFramePresented(serial, true); },
                Qt::QueuedConnection);
        }
    } else if (hasShm) {
        const uint64_t serial = shm.serial;
        const bool ok = node->applyShmFrame(shm.image);
        sendAckImmediate(serial);
        if (ok) {
            QMetaObject::invokeMethod(
                this,
                [this, serial]() { onFramePresented(serial, false); },
                Qt::QueuedConnection);
        }
    }

    node->setRect(boundingRect());
    return node;
}

void WePlasmaSurfaceItem::onFramePresented(quint64 serial, bool usedDmabuf) {
    Q_UNUSED(serial);
    setUsingDmaBuf(usedDmabuf);
    ++m_presentedFrames;
    Q_EMIT presentedFramesChanged();
}

void WePlasmaSurfaceItem::setStatusText(const QString& text) {
    if (m_statusText == text) return;
    m_statusText = text;
    Q_EMIT statusTextChanged();
}

void WePlasmaSurfaceItem::setConnected(bool value) {
    if (m_connected == value) return;
    m_connected = value;
    Q_EMIT connectedChanged();
}

void WePlasmaSurfaceItem::setInteractive(bool value) {
    if (m_interactive == value) return;
    m_interactive = value;
    Q_EMIT interactiveChanged();
}

void WePlasmaSurfaceItem::setUsingDmaBuf(bool value) {
    if (m_usingDmaBuf == value) return;
    m_usingDmaBuf = value;
    Q_EMIT usingDmaBufChanged();
}
