#pragma once

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define WE_PLASMA_PROTOCOL_MAGIC 0x5745504Cu /* 'WEPL' */
#define WE_PLASMA_PROTOCOL_VERSION 1u
#define WE_PLASMA_MAX_PLANES 4u
#define WE_PLASMA_MAX_OUTPUT_NAME 64u
#define WE_PLASMA_MAX_DMABUF_FORMATS 128u
#define WE_PLASMA_INVALID_BUFFER_ID 0xFFFFFFFFu

typedef enum WePlasmaMessageKind {
    /* Client (Plasma QML plugin) -> Server (we-layerd) */
    WE_PLASMA_MSG_HELLO = 1,
    WE_PLASMA_MSG_RESIZE = 2,
    WE_PLASMA_MSG_FRAME_ACK = 3,
    WE_PLASMA_MSG_POINTER_EVENT = 4,
    WE_PLASMA_MSG_DMABUF_FORMATS = 5,

    /* Server (we-layerd) -> Client (Plasma QML plugin) */
    WE_PLASMA_MSG_WELCOME = 100,
    WE_PLASMA_MSG_FRAME_DMABUF = 101,
    WE_PLASMA_MSG_FRAME_SHM = 102,
    WE_PLASMA_MSG_CLEAR = 103
} WePlasmaMessageKind;

typedef enum WePlasmaGraphicsApi {
    WE_PLASMA_API_UNKNOWN = 0,
    WE_PLASMA_API_OPENGL = 1,
    WE_PLASMA_API_VULKAN = 2,
    WE_PLASMA_API_SOFTWARE = 3
} WePlasmaGraphicsApi;

typedef enum WePlasmaPointerEventType {
    WE_PLASMA_POINTER_MOVE = 1,
    WE_PLASMA_POINTER_DOWN = 2,
    WE_PLASMA_POINTER_UP = 3,
    WE_PLASMA_POINTER_WHEEL = 4,
    WE_PLASMA_POINTER_FOCUS = 5
} WePlasmaPointerEventType;

typedef enum WePlasmaShmFormat {
    /* Matches wl_shm::Format::Xrgb8888 / Qt QImage::Format_RGB32 (little-endian BGRX) */
    WE_PLASMA_SHM_XRGB8888 = 0,
    /* Matches wl_shm::Format::Argb8888 / Qt QImage::Format_ARGB32_Premultiplied */
    WE_PLASMA_SHM_ARGB8888 = 1
} WePlasmaShmFormat;

typedef struct WePlasmaHeader {
    uint32_t magic;
    uint32_t version;
    uint32_t kind;
    uint32_t payload_size;
} WePlasmaHeader;

typedef struct WePlasmaHello {
    WePlasmaHeader header;
    uint32_t width;
    uint32_t height;
    uint32_t scale_milli;
    uint32_t graphics_api;
    uint8_t supports_dmabuf;
    uint8_t supports_modifiers;
    uint8_t supports_external_oes;
    uint8_t _pad;
    char output_name[WE_PLASMA_MAX_OUTPUT_NAME];
} WePlasmaHello;

typedef struct WePlasmaResize {
    WePlasmaHeader header;
    uint32_t width;
    uint32_t height;
    uint32_t scale_milli;
    uint32_t _pad;
} WePlasmaResize;

typedef struct WePlasmaFrameAck {
    WePlasmaHeader header;
    uint64_t serial;
} WePlasmaFrameAck;

typedef struct WePlasmaPointerEvent {
    WePlasmaHeader header;
    uint32_t event_type;
    float x;
    float y;
    int32_t button_or_dx;
    int32_t extra_or_dy;
    uint32_t _pad;
} WePlasmaPointerEvent;

typedef struct WePlasmaDmabufFormatEntry {
    uint32_t fourcc;
    uint32_t _pad;
    uint64_t modifier;
} WePlasmaDmabufFormatEntry;

typedef struct WePlasmaDmabufFormats {
    WePlasmaHeader header;
    uint32_t count;
    uint32_t _pad;
    WePlasmaDmabufFormatEntry entries[WE_PLASMA_MAX_DMABUF_FORMATS];
} WePlasmaDmabufFormats;

typedef struct WePlasmaWelcome {
    WePlasmaHeader header;
    uint8_t interactive;
    uint8_t prefer_dmabuf;
    uint8_t allow_shm_fallback;
    uint8_t _pad;
    uint32_t fps;
} WePlasmaWelcome;

typedef struct WePlasmaFrameDmabuf {
    WePlasmaHeader header;
    uint64_t serial;
    uint64_t pts_ns;
    uint64_t drm_modifier;
    uint32_t width;
    uint32_t height;
    uint32_t drm_fourcc;
    uint32_t flags;
    uint32_t buffer_id;
    uint32_t num_planes;
    uint8_t fds_omitted;
    uint8_t y_inverted;
    uint8_t _pad[2];
    uint32_t plane_offsets[WE_PLASMA_MAX_PLANES];
    uint32_t plane_strides[WE_PLASMA_MAX_PLANES];
} WePlasmaFrameDmabuf;

typedef struct WePlasmaFrameShm {
    WePlasmaHeader header;
    uint64_t serial;
    uint64_t pts_ns;
    uint32_t width;
    uint32_t height;
    uint32_t stride;
    uint32_t size;
    uint32_t format;
    uint32_t _pad;
} WePlasmaFrameShm;

typedef struct WePlasmaClear {
    WePlasmaHeader header;
    uint32_t reason;
    uint32_t _pad;
} WePlasmaClear;

#ifdef __cplusplus
}
#endif
