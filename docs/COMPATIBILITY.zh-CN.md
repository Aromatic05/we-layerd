# 兼容性矩阵

本文档对照 **Wallpaper Engine 官方设计文档**（[docs.wallpaperengine.io](https://docs.wallpaperengine.io/)），记录 **we-layerd** 及其内置渲染器 **wallpaper-engine-renderer** 对原版特性的支持现状，以及 Linux Wayland、GNOME、GPU 与 macOS（Apple Silicon）平台的兼容情况。

**状态说明：**
- **已支持（Supported）**：已实现并通过创意工坊壁纸或自动化测试验证。
- **部分支持（Partial）**：核心路径可用，但存在明确的功能限制或边界问题。
- **尚未支持（Not yet）**：仅做了字段/占位解析，或尚未实现。

## 目录

- [1. Scene — 图层与资源](#1-scene--图层与资源)
- [2. Scene — 内置特效（对照官方 6 大分类）](#2-scene--内置特效对照官方-6-大分类)
- [3. Scene — 3D、相机与光照](#3-scene--3d相机与光照)
- [4. Scene — Puppet Warp 与骨骼动画](#4-scene--puppet-warp-与骨骼动画)
- [5. Scene — 粒子系统（对照官方组件规范）](#5-scene--粒子系统对照官方组件规范)
- [6. Scene — SceneScript（对照官方参考）](#6-scene--scenescript对照官方参考)
- [7. Scene — 音频](#7-scene--音频)
- [8. Video 视频壁纸](#8-video-视频壁纸)
- [9. Web 网页壁纸（对照官方 Web API 与 CEF / WKWebView）](#9-web-网页壁纸对照官方-web-api-与-cef--wkwebview)
- [10. Linux Wayland 合成器与 GPU 支持矩阵](#10-linux-wayland-合成器与-gpu-支持矩阵)
- [11. macOS（Apple Silicon）平台支持](#11-macosapple-silicon平台支持)

---

## 1. Scene — 图层与资源

| 特性 | 状态 | 说明 |
| --- | --- | --- |
| Image / Solid 图层 | 已支持 | 支持对齐、缩放、透明度、染色与层级变换。 |
| Composition / Fullscreen 图层 | 已支持 | 支持离屏渲染目标（`_rt_*`）、嵌套合成与遮罩。 |
| Text 图层 | 已支持 | FreeType 排版、300 DPI 字号缩放，支持 SceneScript 动态改字。 |
| `.pkg` 资源包文件系统 | 已支持 | 直接从 Wallpaper Engine `.pkg` 包或散文件加载资源。 |
| TEX 纹理格式 | 已支持 | RGBA8888、DXT1、DXT3、DXT5、RG88、R8；支持 mipmap 与寻址模式。 |
| 动态 GIF 与内嵌视频纹理 | 已支持 | VA-API（Vulkan `VAMemory` / Intel 直出 DMA-BUF）、NVIDIA CUDA NV12 或 CPU 回退。 |
| Sprite Sheet 与图集 | 已支持 | 支持序列帧动画与 UV 变换。 |
| 用户属性（User Properties） | 已支持 | 开关、滑块、下拉、颜色、文本、文件、目录；支持在 `we-gui` 中热更新生效。 |

## 2. Scene — 内置特效（对照官方 6 大分类）

原版 Wallpaper Engine 的内置特效以 Shader/Effect 包的形式存放在本地 Steam `assets/effects/` 目录中。本渲染器已实现多通道渲染图、自定义 Shader combos、`_rt_FullFrameBuffer` / `_rt_imageLayerComposite` 绑定、ping-pong FBO 帧间反馈（`_rt_effect_pingpong_a_`/`b_`）以及上一帧光标 uniform 追踪。

| 官方分类 | 官方内置特效列表 | 状态 | 说明 |
| --- | --- | --- | --- |
| **动画类（Animation，12 种）** | Foliage Sway、Iris Movement、Pulse、Cloud Motion、Scroll、Shake、Spin、Swing、Twirl、Water Flow、Water Ripple、Water Waves | 已支持 | 通过本地 `assets/effects/` 着色器与动画 uniform 驱动。 |
| **模糊类（Blur，4 种）** | Blur、Blur Precise、Motion Blur、Radial Blur | 已支持 | 支持多通道 ping-pong FBO 帧间反馈（如 `Motion Blur`）。 |
| **交互类（Interactive，4 种）** | Cursor Ripple、Advanced Fluid Simulation、Depth Parallax、X-Ray | 已支持 | 支持上一帧光标位置追踪（`previousMousePos`）、FBO 反馈与视差坐标映射。 |
| **着色与叠效类（Colorization，16 种）** | Blend、Blend Gradient、Chromatic Aberration、Clouds、Color Key、Film Grain、Glitter、Shimmer、Fire、Light Shafts、Nitro、Opacity、Reflection、Tint、VHS、Water Caustics | 已支持 | 支持 ColorBlendMode、遮罩默认贴图绑定及终通道屏幕坐标绘制。 |
| **畸变类（Distortion，5 种）** | Fisheye、Perspective、Refraction、Skew、Transform | 已支持 | 支持法线贴图折射与透视变形通道。 |
| **增强类（Enhancement，4 种）** | Edge Detection、God Rays、Local Contrast、Shine | 已支持 | 支持多通道亮部提取与径向/定向光束通道。 |
| **全局后处理** | Global Bloom（`bloom*`、`bloomhdr*`）、MSAA | 已支持 | 支持场景泛光参数与屏幕 MSAA 渲染目标。 |

## 3. Scene — 3D、相机与光照

| 特性 | 状态 | 说明 |
| --- | --- | --- |
| 3D 模型（`.mdl`） | 已支持 | 透视相机、FOV 尺寸计算、深度缓冲及 `MDMP` 网格属性选择。 |
| 相机缩放与抖动（Zoom / Shake） | 已支持 | 支持相机动画缩放与抖动偏移。 |
| 3D 模型相机路径（Camera Path） | 已支持 | 支持多段关键帧相机路径（`Scene3DModelCameraPath`）。 |
| 透明物体深度排序 | 部分支持 | 基础深度与混合排序可用，但复杂 3D/透视透明叠加场景仍可能出现次序偏差。 |
| 环境光 / 点光 / 方向光 / 聚光灯 | 已支持 | 完整解析方向光/聚光灯/点光源参数（`exponent`、`coneinner`/`coneouter`、`castshadow`、`cascadedistance0..2`）并展开 `#require LightingV1` PBR 光照。 |
| 方向光级联阴影（`_rt_shadowAtlas`） | 已支持 | 3 级纹素对齐方向光级联阴影矩阵、`2048×2048` `_rt_shadowAtlas`（Vulkan 深度比较采样器）及 `castshadow` 网格前置级联渲染通道。 |
| 聚光灯 Cookie（`_alias_lightCookie`） | 已支持 | 支持自定义聚光灯 `cookie` 纹理动态解析（缺省回退至 `cookie/flashlight1`）并在 `LightingV1` 中结合锥角衰减投影。 |

## 4. Scene — Puppet Warp 与骨骼动画

| 特性 | 状态 | 说明 |
| --- | --- | --- |
| 网格与骨骼（`MDLS` / `MDLB`） | 已支持 | 蒙皮网格、骨骼父子层级与骨骼透明度。 |
| 骨骼动画（`MDLA`） | 已支持 | 循环/单次/镜像模式、多动画层混合与 `ended` 回调。 |
| 挂点附件（`MDAT`） | 已支持 | 解析挂点记录并应用子图层挂载变换。 |
| 网格遮罩与透视裁剪 | 已支持 | 支持遮罩组合与透视裁剪保护。 |
| 形变动画（Shape / Morph Animations，`MDLA6`） | 已支持 | 已完整解码并驱动 `MDLA6` morph targets。 |
| 脚本点击与光标交互 | 已支持 | Puppet 点击交互独立于 uniform 正常分发。 |
| 交互式变形与平移弹簧（Warps / Springs） | 已支持 | 支持鼠标拖拽抓取物理骨骼并产生弹性形变、遵循 `maxdistance` 限幅，松手后弹簧骨骼自动回弹（刚体骨骼保持位姿）。 |
| 骨骼物理模拟（Bone Simulation） | 已支持 | 解析 `MDLS` 骨骼 `simulation_json`（`spring`/`rigid` 模式、旋转与平移刚度/阻尼/惯性、重力与转角/力矩限制）。 |

## 5. Scene — 粒子系统（对照官方组件规范）

### 渲染器（Renderers，4 种）

| 渲染器 | 状态 | 说明 |
| --- | --- | --- |
| Sprite Renderer | 已支持 | 标准公告牌精灵与序列帧图集。 |
| Sprite Trail Renderer（`spritetrail`） | 已支持 | 按速度拉伸的拖尾精灵。 |
| Rope Renderer（`rope`） | 已支持 | 连续丝带/绳索渲染。 |
| Rope Trail Renderer（`ropetrail`） | 部分支持 | 目前暂映射为 `spritetrail`（未做绳索细分）。 |

### 发射器（Emitters，3 种）

| 发射器 | 状态 | 说明 |
| --- | --- | --- |
| Box random（`boxrandom`） | 已支持 | 支持高密度 32 位索引防回绕与预热（Warmup）。 |
| Sphere random（`sphererandom`） | 已支持 | 支持周期发射与音频响应发射。 |
| Layer image（`layerimage`） | 已支持 | 官方 3 种发射器已全部实现（3 / 3）；支持按不透明采样点生成粒子并继承颜色/透明度（无像素缓存时自动回退至矩形区域）。 |

### 初始化器（Initializers，16 种）

| 初始化器 | 状态 | 说明 |
| --- | --- | --- |
| Lifetime random、Size random、Color random、HSV color random、Color list、Alpha random、Velocity random、Turbulent velocity random、Rotation random、Angular velocity random、Position offset random、Position around control point（`mapsequencearoundcontrolpoint`）、Position between control points（`mapsequencebetweencontrolpoints`）、Inherit control point velocity（`inheritcontrolpointvelocity`）、Remap initial value（`remapinitialvalue`）、Inherit value from event（`inheritinitialvaluefromevent`） | 已支持 | 官方 16 种初始化器已全部实现（16 / 16）；支持用户属性实时颜色覆盖。 |

### 算子（Operators，24 种）

| 算子 | 状态 | 说明 |
| --- | --- | --- |
| Movement、Angular movement、Alpha fade、Size change、Color change、Alpha change、Oscillate position、Oscillate alpha、Oscillate size、Control point force（`controlpointattract`）、Maintain distance to control point、Maintain distance between control points、Reduce movement near control point、Turbulence、Vortex（`vortex` / `vortex_v2`）、Cap velocity、Boids、Remap value、Inherit value from event（`inheritvaluefromevent`）、Collision plane、Collision sphere、Collision bounds、Collision quad（`collisionquad`）、Collision model（`collisionmodel`） | 已支持 | 官方 24 种算子已全部实现（24 / 24；当前为标量 CPU 更新，尚未 SIMD 化）。 |

### 子粒子与控制点

| 特性 | 状态 | 说明 |
| --- | --- | --- |
| 子粒子系统（Children） | 已支持 | 支持基于父粒子事件生成的子粒子系统。 |
| 控制点（`0..7`）与鼠标跟随 | 已支持 | 控制点坐标与鼠标跟随绑定。 |
| 音频响应粒子 | 已支持 | 由 64 档双声道音频频谱驱动（`audioprocessingmode`）。 |

## 6. Scene — SceneScript（对照官方参考）

| 类别 | API | 状态 | 说明 |
| --- | --- | --- | --- |
| **全局对象与模块** | `engine`、`input`、`thisScene`、`thisLayer`、`thisObject`、`console`、`shared`、`localStorage`、`WEMath`、`WEColor`、`WEVector` | 已支持 | QuickJS 运行时；`localStorage` 支持按屏幕/全局分桶及损坏自动恢复。 |
| **数学类型** | `Vec2`、`Vec3`、`Mat4` | 已支持 | — |
| **数学类型（`Mat3`）** | `Mat3` | 已支持 | 3×3 单位矩阵，支持 `translation()` 与 `Mat3.fromArray()`。 |
| **生命周期与系统事件** | `init`、`update`、`destroy`、`resizeScreen`、`applyUserProperties`、`applyGeneralSettings` | 已支持 | 含 `engine.screenResolution` 与 `canvasSize`。 |
| **指针事件** | `cursorEnter`、`cursorLeave`、`cursorMove`、`cursorDown`、`cursorUp` | 已支持 | 由 Wayland 指针输入实时转发。 |
| **音频与媒体事件** | `engine.registerAudioBuffers`、`mediaStatusChanged`、`mediaPropertiesChanged`、`mediaPlaybackChanged`、`mediaThumbnailChanged` | 已支持 | 分别桥接 PipeWire/PulseAudio monitor 与 MPRIS。 |
| **媒体进度事件** | `mediaTimelineChanged` | 已支持 | 媒体状态更新时自动分发 `position` 与 `duration`。 |
| **图层与资源类** | `IImageLayer`、`ITextLayer`、`IParticleSystem`、`ISoundLayer`、`IAnimationLayer`、`IEffect`、`IMaterial`、`CameraTransforms` | 已支持 | 覆盖常规属性、动画、骨骼/挂点矩阵及特效控制。 |
| **动态模型 / 视频纹理控制** | `IModelData`（`createModelData`/`destroyModelData`）、`IVideoTexture`（`getVideoTexture()`） | 已支持 | 支持动态模型顶点/索引句柄生命周期管理及视频纹理播放/进度/倍速/时长/就绪状态控制。 |

## 7. Scene — 音频

| 特性 | 状态 | 说明 |
| --- | --- | --- |
| 循环 / 随机 / 队列播放 | 已支持 | 并提供可选的 `force_loop_one_shot` 兼容开关，兼容单次可见音频。 |
| 音频可视化 / FFT 频谱 | 已支持 | 可选采集 PipeWire/PulseAudio monitor 输出 64 档双声道频谱。 |
| 3D 空间音效（`spatialization`） | 已支持 | 基于音源相对位置提供等功率立体声声像（panning）与 `mindistance`/`maxdistance` 距离衰减。 |

## 8. Video 视频壁纸

| 特性 | 状态 | 说明 |
| --- | --- | --- |
| VA-API DMA-BUF 零拷贝 | 已支持 | 在 GStreamer `>= 1.24.3` 上走 `vapostproc` `DMA_DRM` 直出路径。 |
| 旧版 GStreamer（`< 1.24.3`）AMD VA-API 兼容 | 已支持 | 自动切换为 `VAMemory` BGRA + `vaExportSurfaceHandle(DRM_PRIME_2)`，绕开 Ubuntu 24.04（GStreamer 1.24.2）的 `AR24`/`ARGB` 通道错位 bug（gstreamer#3354），同时保持零拷贝。 |
| 共享内存（SHM）回退 | 已支持 | `allow_shm_fallback = true` 时自动回退，或通过 `prefer_dmabuf = false` 手动指定。 |
| 播放控制 | 已支持 | 实时音量、静音、倍速、暂停/恢复与无缝循环。 |

## 9. Web 网页壁纸（对照官方 Web API 与 CEF / WKWebView）

| 特性 / API | 状态 | 说明 |
| --- | --- | --- |
| 离屏 / 原生网页渲染 | 已支持 | Linux `x86_64` 使用 CEF OSR（`OnAcceleratedPaint` DMA-BUF）；macOS Apple Silicon 使用原生 `WKWebView`。 |
| `wallpaperPropertyListener.applyUserProperties` | 已支持 | 通过 `Object.defineProperty` 处理页面延迟挂载监听器时的属性补发。 |
| `wallpaperPropertyListener.applyGeneralProperties` | 已支持 | 通过属性桥接转发通用设置（如 `fps`）。 |
| `wallpaperPropertyListener.setPaused` | 已支持 | 已接入运行时暂停/恢复状态，并通过属性桥接分发。 |
| `wallpaperRegisterAudioListener` | 已支持 | 接收 64 档双声道桌面音频频谱。 |
| `wallpaperRegisterMedia*Listener`（Status/Properties/Playback/Thumbnail） | 已支持 | 桥接实时 MPRIS 状态、曲目元数据、播放状态与 `#rrggbb` 缩略图配色（支持延迟注册补发）。 |
| 输入与音量 | 已支持 | 转发鼠标移动/点击/滚轮，支持音量调节。 |
| `userDirectoryFilesAddedOrChanged` / `Removed` | 已支持 | 属性桥接支持延迟注册补发，并在加载时自动扫描 `type: "directory"` 用户属性目录。 |
| `wallpaperRegisterMediaTimelineListener` | 部分支持 | 已注册监听器 API，MPRIS 播放进度/总时长桥接尚未接入。 |
| `wallpaperPluginListener`（RGB 硬件 / iCUE / Chroma） | 尚未支持 | 暂未计划在 Linux 桌面运行时中支持。 |
| CPU `OnPaint` / SHM 自动回退（Linux CEF） | 已支持 | 当消费端不支持对应 DRM modifier、加速帧超时或 DMA-BUF 发布连续失败时，自动切换为 CPU `OnPaint` / SHM 输出。 |
| WebGL `mediump`/`lowp` → `highp` 精度提升与 CEF 156+ AMD DCC 保护 | 已支持 | 仅在驱动 `MEDIUM_FLOAT` 精度窄于 `HIGH_FLOAT` 时提升精度，并在 CEF ≥ 156 时自动附加 `AMD_DEBUG=nodcc`。 |

---

## 10. Linux Wayland 合成器与 GPU 支持矩阵

### 合成器

| 合成器 | 呈现后端 | 多屏模式（`per-output` / `clone` / `span`） | 窗口规则（全屏 / 最大化 / 按应用） | 锁屏 / 空闲暂停 |
| --- | --- | --- | --- | --- |
| **KWin（KDE Plasma）** | `wlr-layer-shell` | 已支持 | 已支持（`zwlr_foreign_toplevel_manager_v1`） | 已支持（`ext-idle-notify-v1` + logind/ScreenSaver） |
| **Hyprland / Sway / wlroots** | `wlr-layer-shell` | 已支持 | 已支持（`zwlr_foreign_toplevel_manager_v1`） | 已支持（`ext-idle-notify-v1` + logind） |
| **Niri** | `wlr-layer-shell` | 已支持 | 已支持（含失焦后残留 fullscreen 状态的兼容处理） | 已支持 |
| **GNOME（Mutter）** | 随包 GNOME Shell 扩展 | 支持按输出独立配置 | 已支持（扩展 `GetWindowStatesV2`，向下兼容 `GetWindowStates`） | 已支持（GNOME ScreenSaver + logind） |
| **Cinnamon（Muffin）** | `wlr-layer-shell`（首次呈帧后自动重启 `cinnamon-background-daemon.service` 以绕过 [linuxmint/muffin#935](https://github.com/linuxmint/muffin/issues/935)） | 已支持 | 已支持（依赖合成器暴露 `zwlr_foreign_toplevel_manager_v1`） | 已支持（logind / ScreenSaver） |

### GPU 渲染路径

| GPU 驱动 | Scene | Video | Web（CEF） |
| --- | --- | --- | --- |
| **AMD（`radeonsi` / RADV）** | Vulkan DMA-BUF 零拷贝 | VA-API DMA-BUF 零拷贝（GStreamer `< 1.24.3` 自动走 `VAMemory` 导出） | CEF DMA-BUF 共享纹理 |
| **Intel（`iHD` / ANV）** | Vulkan DMA-BUF 零拷贝（场景视频纹理支持直出 VA DMA-BUF） | VA-API DMA-BUF 零拷贝 | CEF DMA-BUF 共享纹理 |
| **NVIDIA（闭源驱动）** | Vulkan DMA-BUF（混合显卡或 modifier 不匹配时自动回退 SHM）；场景视频纹理支持 CUDA NV12 | SHM 回退（若 `nvidia-vaapi-driver` 提供兼容 RGB DMA-BUF 亦可走 VA-API） | CEF DMA-BUF（视驱动与 EGL 环境可能需要软件路径） |

---

## 11. macOS（Apple Silicon）平台支持

需要 **Apple Silicon 芯片**与 **macOS 13.0 及以上系统**。

| 领域 | 状态 | 说明 |
| --- | --- | --- |
| **场景（Scene）壁纸** | 已支持 | 通过 Vulkan / MoltenVK 在 Metal 上原生渲染，集成 CoreText 文字排版与 AVFoundation 视频纹理。 |
| **视频（Video）壁纸** | 已支持 | 原生 `AVFoundation` 播放并挂载到桌面层窗口。 |
| **网页（Web）壁纸** | 已支持 | 原生 `WKWebView` 呈现，支持属性与音频频谱桥接。 |
| **多显示器与独立播放列表** | 已支持 | 支持按显示器分别配置壁纸、播放列表与用户属性。 |
| **壁纸音频播放** | 已支持 | 原生 CoreAudio 播放，遵循音量与静音设置。 |
| **桌面音频频谱（64 档）** | 已支持 | 原生 **CoreAudio Process Tap** 采集（首次开启时会申请系统音频采集权限）。 |
| **开机自启动** | 已支持 | 原生 `~/Library/LaunchAgents` 菜单栏启动项（`io.github.aromatic05.we-gui`），可在 `we-gui` 内一键开关；从菜单栏退出应用时会同时停止壁纸守护进程。 |
| **独立应用打包** | 已支持 | `package/macos/build.sh --release --dmg` 生成零外部依赖的 `WE Layerd.app` 与 `.dmg`（已内置 `we-workshop-helper`）。 |
| **内置 Steam 创意工坊浏览器** | 已支持 | 内置纯 Rust 独立 Steam CM/Depot/UGC 后端（`we-workshop-helper`），支持扫码/账号密码登录、壁纸下载与按需同步场景共享资源 `assets/`。 |
