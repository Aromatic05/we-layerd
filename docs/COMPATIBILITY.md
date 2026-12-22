# Compatibility Matrix

This document tracks **we-layerd** and its bundled **wallpaper-engine-renderer** compatibility against the official **Wallpaper Engine** feature specification ([docs.wallpaperengine.io](https://docs.wallpaperengine.io/)), alongside Linux Wayland, GNOME, GPU, and macOS (Apple Silicon) platform support.

**Legend:**
- **Supported** — Implemented and verified against Workshop wallpapers or test suites.
- **Partial** — Core path works, with specific limitations noted.
- **Not yet** — Parsed as metadata/placeholder or not implemented yet.

## Table of Contents

- [1. Scene — Layers & Assets](#1-scene--layers--assets)
- [2. Scene — Built-in Effects (Official 6 Categories)](#2-scene--built-in-effects-official-6-categories)
- [3. Scene — 3D, Camera & Lighting](#3-scene--3d-camera--lighting)
- [4. Scene — Puppet Warp & Skeletal Animation](#4-scene--puppet-warp--skeletal-animation)
- [5. Scene — Particle Systems (Official Components)](#5-scene--particle-systems-official-components)
- [6. Scene — SceneScript (Official Reference)](#6-scene--scenescript-official-reference)
- [7. Scene — Audio](#7-scene--audio)
- [8. Video Wallpapers](#8-video-wallpapers)
- [9. Web Wallpapers (Official Web APIs & CEF / WKWebView)](#9-web-wallpapers-official-web-apis--cef--wkwebview)
- [10. Linux Wayland Compositor & GPU Matrix](#10-linux-wayland-compositor--gpu-matrix)
- [11. macOS (Apple Silicon) Platform Support](#11-macos-apple-silicon-platform-support)

---

## 1. Scene — Layers & Assets

| Feature | Status | Notes |
| --- | --- | --- |
| Image & Solid layers | Supported | Alignment, scaling, alpha, tint, and per-layer transforms. |
| Composition & Fullscreen layers | Supported | Off-screen render targets (`_rt_*`), nested compositing, and masks. |
| Text layers | Supported | FreeType layout, 300 DPI point-size scaling, and SceneScript text updates. |
| `.pkg` package filesystem | Supported | Direct loading from Wallpaper Engine `.pkg` archives and loose files. |
| TEX image formats | Supported | RGBA8888, DXT1, DXT3, DXT5, RG88, R8; mipmaps and clamp/repeat flags. |
| Animated GIF & embedded video textures | Supported | VA-API (`VAMemory` / direct DMA-BUF on Intel), CUDA NV12 (NVIDIA), or CPU fallback. |
| Sprite sheets & atlases | Supported | Animated sprite frames and UV transforms. |
| User properties | Supported | Bool, slider, combo, color, text, file, and directory properties; live in-place updates from `we-gui`. |

## 2. Scene — Built-in Effects (Official 6 Categories)

Wallpaper Engine's built-in effects are shader/effect packages loaded from the local Steam `assets/effects/` directory. Our renderer implements the required multi-pass render graph, custom shader combos, `_rt_FullFrameBuffer` / `_rt_imageLayerComposite` bindings, ping-pong FBO feedback (`_rt_effect_pingpong_a_`/`b_`), and previous-frame cursor uniforms.

| Category | Official Built-in Effects | Status | Notes |
| --- | --- | --- | --- |
| **Animation (12)** | Foliage Sway, Iris Movement, Pulse, Cloud Motion, Scroll, Shake, Spin, Swing, Twirl, Water Flow, Water Ripple, Water Waves | Supported | Driven by Steam `assets/effects/` shaders and animated uniforms. |
| **Blur (4)** | Blur, Blur Precise, Motion Blur, Radial Blur | Supported | Includes multi-pass ping-pong FBO feedback for temporal accumulation (`Motion Blur`). |
| **Interactive (4)** | Cursor Ripple, Advanced Fluid Simulation, Depth Parallax, X-Ray | Supported | Previous-frame cursor tracking (`previousMousePos`) + feedback FBOs + parallax cursor mapping. |
| **Colorization (16)** | Blend, Blend Gradient, Chromatic Aberration, Clouds, Color Key, Film Grain, Glitter, Shimmer, Fire, Light Shafts, Nitro, Opacity, Reflection, Tint, VHS, Water Caustics | Supported | Includes ColorBlendMode, paint-default mask textures, and final-pass screen positioning. |
| **Distortion (5)** | Fisheye, Perspective, Refraction, Skew, Transform | Supported | Normal-map distortion and perspective warp passes. |
| **Enhancement (4)** | Edge Detection, God Rays, Local Contrast, Shine | Supported | Multi-pass bright-extract and directional/radial ray passes. |
| **Global Post-Processing** | Global Bloom (`bloom*`, `bloomhdr*`), MSAA | Supported | Scene bloom parameters and MSAA screen render target. |

## 3. Scene — 3D, Camera & Lighting

| Feature | Status | Notes |
| --- | --- | --- |
| 3D Models (`.mdl`) | Supported | Perspective camera, FOV sizing, depth buffer, and mesh attribute flags (`MDMP`). |
| Camera Zoom & Shake | Supported | Animated camera zoom and shake offsets. |
| 3D Model Camera Paths | Supported | Multi-segment keyframe camera paths (`Scene3DModelCameraPath`). |
| Transparent depth draw ordering | Partial | Basic depth & blend ordering works; complex mixed 3D/perspective transparent sorting still has edge cases. |
| Ambient / Point / Directional / Spot lights | Supported | Parses directional/spot/point light metadata (`exponent`, `coneinner`/`coneouter`, `castshadow`, `cascadedistance0..2`) and expands `#require LightingV1` PBR lighting. |
| Directional shadow cascades (`_rt_shadowAtlas`) | Supported | 3-cascade texel-snapped directional shadow matrices, `2048×2048` `_rt_shadowAtlas` with Vulkan depth-compare sampler, and pre-main cascade passes for `castshadow` meshes. |
| Spotlight cookies (`_alias_lightCookie`) | Supported | Resolves custom spotlight `cookie` textures (falling back to `cookie/flashlight1`) and projects them in `LightingV1` with cone attenuation. |

## 4. Scene — Puppet Warp & Skeletal Animation

| Feature | Status | Notes |
| --- | --- | --- |
| Mesh & Skeleton (`MDLS` / `MDLB`) | Supported | Skinned meshes, bone hierarchy, and bone opacity. |
| Skeletal Animation (`MDLA`) | Supported | Loop/single/mirror modes, animation layers, blending, and `ended` callbacks. |
| Attachments (`MDAT`) | Supported | Attachment parsing and child layer attachment transforms. |
| Mesh masks & perspective clipping | Supported | Authored mask combos and perspective clipping guards. |
| Shape / Morph Animations (`MDLA6`) | Supported | Decodes and animates `MDLA6` morph targets. |
| Scripted puppet click & cursor events | Supported | Click/cursor dispatch works independently of shader uniforms. |
| Interactive puppet warps & translation springs | Supported | Mouse-drag elastic bone grab/pull with `maxdistance` clamping and spring rebound (or rigid hold on release). |
| Bone physics simulation | Supported | Parses `MDLS` bone `simulation_json` (`spring`/`rigid` modes, rotational & translational stiffness/friction/inertia, gravity, rotation/torque limits). |

## 5. Scene — Particle Systems (Official Components)

### Renderers (4)

| Renderer | Status | Notes |
| --- | --- | --- |
| Sprite Renderer | Supported | Standard billboard sprites and animated sprite sheets. |
| Sprite Trail Renderer (`spritetrail`) | Supported | Velocity-stretched trail sprites. |
| Rope Renderer (`rope`) | Supported | Connected ribbon/rope segments. |
| Rope Trail Renderer (`ropetrail`) | Partial | Currently mapped to `spritetrail` without rope subdivision. |

### Emitters (3)

| Emitter | Status | Notes |
| --- | --- | --- |
| Box random (`boxrandom`) | Supported | Includes dense emitter 32-bit indices and warmup. |
| Sphere random (`sphererandom`) | Supported | Includes periodic duration/delay and audio-responsive emission. |
| Layer image (`layerimage`) | Supported | 3 / 3 official emitters implemented; spawns from sampled opaque layer pixels (with color/alpha inheritance and rect fallback). |

### Initializers (16)

| Initializers | Status | Notes |
| --- | --- | --- |
| Lifetime random, Size random, Color random, HSV color random, Color list, Alpha random, Velocity random, Turbulent velocity random, Rotation random, Angular velocity random, Position offset random, Position around control point (`mapsequencearoundcontrolpoint`), Position between control points (`mapsequencebetweencontrolpoints`), Inherit control point velocity (`inheritcontrolpointvelocity`), Remap initial value (`remapinitialvalue`), Inherit value from event (`inheritinitialvaluefromevent`) | Supported | 16 / 16 official initializers implemented; live user-property color overrides supported. |

### Operators (24)

| Operators | Status | Notes |
| --- | --- | --- |
| Movement, Angular movement, Alpha fade, Size change, Color change, Alpha change, Oscillate position, Oscillate alpha, Oscillate size, Control point force (`controlpointattract`), Maintain distance to control point, Maintain distance between control points, Reduce movement near control point, Turbulence, Vortex (`vortex` / `vortex_v2`), Cap velocity, Boids, Remap value, Inherit value from event (`inheritvaluefromevent`), Collision plane, Collision sphere, Collision bounds, Collision quad (`collisionquad`), Collision model (`collisionmodel`) | Supported | 24 / 24 official operators implemented (scalar CPU updates; SIMD optimization pending). |

### Children & Control Points

| Feature | Status | Notes |
| --- | --- | --- |
| Child particle systems | Supported | Event-spawned child particle systems anchored to parent particles. |
| Control points (`0..7`) & Mouse follow | Supported | Control point positions and mouse-follow bindings. |
| Audio-reactive particles | Supported | Driven by the 64-bin stereo audio spectrum (`audioprocessingmode`). |

## 6. Scene — SceneScript (Official Reference)

| Category | APIs | Status | Notes |
| --- | --- | --- | --- |
| **Globals & Modules** | `engine`, `input`, `thisScene`, `thisLayer`, `thisObject`, `console`, `shared`, `localStorage`, `WEMath`, `WEColor`, `WEVector` | Supported | QuickJS runtime; `localStorage` supports per-screen/global buckets with recovery. |
| **Math Types** | `Vec2`, `Vec3`, `Mat4` | Supported | — |
| **Math Types (`Mat3`)** | `Mat3` | Supported | 3×3 identity matrix with `translation()` and `Mat3.fromArray()`. |
| **Lifecycle & System Events** | `init`, `update`, `destroy`, `resizeScreen`, `applyUserProperties`, `applyGeneralSettings` | Supported | Includes `engine.screenResolution` and `canvasSize`. |
| **Cursor Events** | `cursorEnter`, `cursorLeave`, `cursorMove`, `cursorDown`, `cursorUp` | Supported | Dispatched from Wayland pointer input. |
| **Audio & Media Events** | `engine.registerAudioBuffers`, `mediaStatusChanged`, `mediaPropertiesChanged`, `mediaPlaybackChanged`, `mediaThumbnailChanged` | Supported | Bridged from PipeWire/PulseAudio monitor and MPRIS. |
| **Media Timeline** | `mediaTimelineChanged` | Supported | Dispatches `position` and `duration` on media state updates. |
| **Layer & Asset Classes** | `IImageLayer`, `ITextLayer`, `IParticleSystem`, `ISoundLayer`, `IAnimationLayer`, `IEffect`, `IMaterial`, `CameraTransforms` | Supported | Covers standard property, animation, bone/attachment matrix, and effect controls. |
| **Dynamic Model / Video Texture APIs** | `IModelData` (`createModelData`/`destroyModelData`), `IVideoTexture` (`getVideoTexture()`) | Supported | Dynamic model vertex/index handle lifecycle and video texture playback/time/rate/duration/readiness controls. |

## 7. Scene — Audio

| Feature | Status | Notes |
| --- | --- | --- |
| Loop / Random / Queue playback | Supported | Including optional `force_loop_one_shot` compatibility toggle for visible one-shot audio. |
| Audio visualization / FFT | Supported | Opt-in PipeWire/PulseAudio monitor capture converted to 64-bin stereo spectrum. |
| 3D Spatial audio (`spatialization`) | Supported | Equal-power stereo panning and `mindistance`/`maxdistance` attenuation relative to scene listener. |

## 8. Video Wallpapers

| Feature | Status | Notes |
| --- | --- | --- |
| VA-API DMA-BUF zero-copy | Supported | Direct `vapostproc` `DMA_DRM` path on GStreamer `>= 1.24.3`. |
| Older GStreamer (`< 1.24.3`) AMD VA-API workaround | Supported | Automatically switches to `VAMemory` BGRA + `vaExportSurfaceHandle(DRM_PRIME_2)` to avoid the GStreamer 1.24.2 `AR24`/`ARGB` channel swap bug (gstreamer#3354) while staying zero-copy. |
| Shared-memory (SHM) fallback | Supported | Automatic fallback when `allow_shm_fallback = true` or forced via `prefer_dmabuf = false`. |
| Playback controls | Supported | Live volume, mute, playback speed, pause/resume, and seamless looping. |

## 9. Web Wallpapers (Official Web APIs & CEF / WKWebView)

| Feature / API | Status | Notes |
| --- | --- | --- |
| Off-screen / native web rendering | Supported | Linux `x86_64` uses CEF OSR (`OnAcceleratedPaint` DMA-BUF); macOS Apple Silicon uses native `WKWebView`. |
| `wallpaperPropertyListener.applyUserProperties` | Supported | Includes `Object.defineProperty` trap to replay properties on late listener assignment. |
| `wallpaperPropertyListener.applyGeneralProperties` | Supported | Forwards general properties (e.g. `fps`) through the property bridge. |
| `wallpaperPropertyListener.setPaused` | Supported | Hooked to runtime pause/resume state and forwarded through the property bridge. |
| `wallpaperRegisterAudioListener` | Supported | Receives the 64-bin stereo desktop audio spectrum. |
| `wallpaperRegisterMedia*Listener` (Status/Properties/Playback/Thumbnail) | Supported | Bridges live MPRIS status, track metadata, playback state, and `#rrggbb` thumbnail palette colors (with late-listener replay). |
| Input & volume | Supported | Pointer movement/clicks/scroll and volume updates. |
| `userDirectoryFilesAddedOrChanged` / `Removed` | Supported | Property bridge queues/replays directory file callbacks and enumerates `type: "directory"` user properties on load. |
| `wallpaperRegisterMediaTimelineListener` | Partial | Listener API is registered; timeline position/duration bridging from MPRIS is not wired yet. |
| `wallpaperPluginListener` (RGB hardware / iCUE / Chroma) | Not yet | Not planned for Linux desktop runtime. |
| Automatic CPU `OnPaint` / SHM fallback (Linux CEF) | Supported | Automatically restarts CEF in CPU `OnPaint` / SHM mode when the consumer lacks DRM modifier support, accelerated frames time out, or DMA-BUF publish fails repeatedly. |
| WebGL `mediump`/`lowp` → `highp` promotion & CEF 156+ AMD DCC guard | Supported | Promotes narrow 16-bit `mediump`/`lowp` shaders to `highp` and appends `AMD_DEBUG=nodcc` for CEF >= 156 GPU subprocesses. |

---

## 10. Linux Wayland Compositor & GPU Matrix

### Compositors

| Compositor | Surface Backend | Multi-Monitor (`per-output` / `clone` / `span`) | Window Rules (Fullscreen / Maximized / Per-App) | Lock / Idle Pause |
| --- | --- | --- | --- | --- |
| **KWin (KDE Plasma)** | `wlr-layer-shell` | Supported | Supported (`zwlr_foreign_toplevel_manager_v1`) | Supported (`ext-idle-notify-v1` + logind/ScreenSaver) |
| **Hyprland / Sway / wlroots** | `wlr-layer-shell` | Supported | Supported (`zwlr_foreign_toplevel_manager_v1`) | Supported (`ext-idle-notify-v1` + logind) |
| **Niri** | `wlr-layer-shell` | Supported | Supported (includes stale-fullscreen workaround) | Supported |
| **GNOME (Mutter)** | Bundled GNOME Shell extension | Per-output supported | Supported via extension `GetWindowStatesV2` (with `GetWindowStates` fallback) | Supported (GNOME ScreenSaver + logind) |
| **Cinnamon (Muffin)** | `wlr-layer-shell` (auto-restarts `cinnamon-background-daemon.service` to work around [linuxmint/muffin#935](https://github.com/linuxmint/muffin/issues/935)) | Supported | Supported (`zwlr_foreign_toplevel_manager_v1` if exposed) | Supported (logind / ScreenSaver) |

### GPU Delivery Paths

| GPU Driver | Scene | Video | Web (CEF) |
| --- | --- | --- | --- |
| **AMD (`radeonsi` / RADV)** | Vulkan DMA-BUF zero-copy | VA-API DMA-BUF zero-copy (auto `VAMemory` export on GStreamer `< 1.24.3`) | CEF DMA-BUF shared texture |
| **Intel (`iHD` / ANV)** | Vulkan DMA-BUF zero-copy (direct VA DMA-BUF for video textures) | VA-API DMA-BUF zero-copy | CEF DMA-BUF shared texture |
| **NVIDIA (proprietary)** | Vulkan DMA-BUF (or SHM fallback on hybrid/modifier mismatch); CUDA NV12 for scene video textures | SHM fallback (or VA-API if `nvidia-vaapi-driver` exposes compatible RGB DMA-BUF) | CEF DMA-BUF (may require SHM/software path depending on driver/EGL setup) |

---

## 11. macOS (Apple Silicon) Platform Support

Requires **Apple Silicon** and **macOS 13.0 or later**.

| Area | Status | Notes |
| --- | --- | --- |
| **Scene wallpapers** | Supported | Native renderer via Vulkan / MoltenVK on Metal, with CoreText text rendering and AVFoundation video textures. |
| **Video wallpapers** | Supported | Native `AVFoundation` playback attached to desktop-level windows. |
| **Web wallpapers** | Supported | Native `WKWebView` with wallpaper property and audio spectrum bridging. |
| **Multi-display & per-display playlists** | Supported | Per-display wallpapers, playlists, and user properties across connected macOS displays. |
| **Wallpaper audio playback** | Supported | Native CoreAudio playback honoring volume and mute controls. |
| **Desktop audio spectrum (64-bin)** | Supported | Native **CoreAudio Process Tap** capture (requires system audio capture permission on first enable). |
| **Login autostart** | Supported | Native `~/Library/LaunchAgents` menu bar agent (`io.github.aromatic05.we-gui`) controlled from `we-gui`; quitting the menu bar app also stops `we-layerd`. |
| **Self-contained packaging** | Supported | `package/macos/build.sh --release --dmg` builds a zero-external-dependency `WE Layerd.app` / `.dmg` (including `we-workshop-helper`). |
| **Steam Workshop in-GUI browser** | Supported | Built-in pure-Rust standalone Steam CM/Depot/UGC backend (`we-workshop-helper`) with QR/credentials sign-in, Workshop downloads, and on-demand Scene `assets/` sync. |
