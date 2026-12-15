#import <AVFoundation/AVFoundation.h>
#import <Cocoa/Cocoa.h>
#import <CoreGraphics/CoreGraphics.h>
#import <CoreMedia/CoreMedia.h>
#import <QuartzCore/CAMetalLayer.h>
#import <QuartzCore/QuartzCore.h>
#import <WebKit/WebKit.h>

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <string>
#include <vector>
#include <xlocale.h>

static NSString* escape_js_line_separators_ns(NSString* input) {
    if (!input) return nil;
    NSString* out = [input stringByReplacingOccurrencesOfString:@"\u2028" withString:@"\\u2028"];
    return [out stringByReplacingOccurrencesOfString:@"\u2029" withString:@"\\u2029"];
}

static int format_c_float(char* buf, size_t size, const char* fmt, double value) {
    // Passing nullptr locale to snprintf_l uses the C locale (always '.' decimal point).
    return snprintf_l(buf, size, nullptr, fmt, value);
}

extern "C" {

struct WeMacosOutputInfo {
    uint32_t display_id;
    uint32_t pixel_width;
    uint32_t pixel_height;
    double logical_x;
    double logical_y;
    double logical_width;
    double logical_height;
    double backing_scale;
    char name[128];
};

struct WeMacosSurfaceInfo {
    uint32_t display_id;
    void* metal_layer;
    uint32_t render_width;
    uint32_t render_height;
    double logical_x;
    double logical_y;
    double logical_width;
    double logical_height;
    char name[128];
};

struct WeMacosTickState {
    double mouse_x;
    double mouse_y;
    uint64_t occluded_mask;
    uint8_t screen_asleep;
    uint8_t session_inactive;
    uint8_t screens_changed;
};

typedef void (*WeMacosOnStartFn)(const WeMacosSurfaceInfo* surfaces,
                                 uint32_t count,
                                 void* userdata);
typedef int32_t (*WeMacosOnTickFn)(const WeMacosTickState* state, void* userdata);
typedef void (*WeMacosOnStopFn)(void* userdata);

static bool fill_output_name(NSScreen* screen, CGDirectDisplayID* display_id,
                             char out_name[128]) {
    NSNumber* number = screen.deviceDescription[@"NSScreenNumber"];
    if (number == nil) return false;
    *display_id = number.unsignedIntValue;
    CFUUIDRef uuid = CGDisplayCreateUUIDFromDisplayID(*display_id);
    if (uuid == nullptr) return false;
    NSString* uuidString = CFBridgingRelease(CFUUIDCreateString(kCFAllocatorDefault, uuid));
    CFRelease(uuid);
    if (uuidString == nil) return false;

    // A single IPC token, with room reserved for the full unique display suffix.
    NSString* label = [[screen.localizedName
        componentsSeparatedByCharactersInSet:[NSCharacterSet whitespaceAndNewlineCharacterSet]]
        componentsJoinedByString:@"-"];
    const char* labelBytes = label.UTF8String;
    if (labelBytes == nullptr) return false;
    size_t labelLength = std::min(std::strlen(labelBytes), size_t{90});
    while ((static_cast<unsigned char>(labelBytes[labelLength]) & 0xC0) == 0x80) {
        --labelLength;
    }
    std::snprintf(out_name, 128, "%.*s-%s", static_cast<int>(labelLength), labelBytes,
                  uuidString.UTF8String);
    return true;
}

uint32_t we_macos_enumerate_outputs(WeMacosOutputInfo* out_buf, uint32_t capacity) {
    @autoreleasepool {
        uint32_t written = 0;
        for (NSScreen* screen in [NSScreen screens]) {
            if (written == capacity) break;
            WeMacosOutputInfo info {};
            if (!fill_output_name(screen, &info.display_id, info.name)) continue;
            CGRect bounds = CGDisplayBounds(info.display_id);
            info.pixel_width = (uint32_t)CGDisplayPixelsWide(info.display_id);
            info.pixel_height = (uint32_t)CGDisplayPixelsHigh(info.display_id);
            if (info.pixel_width == 0) {
                info.pixel_width = (uint32_t)std::llround(bounds.size.width * screen.backingScaleFactor);
            }
            if (info.pixel_height == 0) {
                info.pixel_height = (uint32_t)std::llround(bounds.size.height * screen.backingScaleFactor);
            }
            info.logical_x = bounds.origin.x;
            info.logical_y = bounds.origin.y;
            info.logical_width = bounds.size.width;
            info.logical_height = bounds.size.height;
            info.backing_scale = screen.backingScaleFactor;
            out_buf[written++] = info;
        }
        return written;
    }
}

} // extern "C"

@interface WeLayerdMetalView : NSView
@end

@implementation WeLayerdMetalView
- (CALayer*)makeBackingLayer {
    return [CAMetalLayer layer];
}
- (BOOL)wantsUpdateLayer {
    return YES;
}
@end

static AVLayerVideoGravity gravity_for_fill_mode(int32_t fill_mode) {
    switch (fill_mode) {
        case 0: return AVLayerVideoGravityResize;           // Stretch / Fill
        case 1: return AVLayerVideoGravityResizeAspect;     // Fit
        default: return AVLayerVideoGravityResizeAspectFill; // Cover / AspectCrop
    }
}

@interface WeLayerdVideoSlot : NSObject
@property (nonatomic, strong) AVQueuePlayer* player;
@property (nonatomic, strong) AVPlayerLooper* looper;
@property (nonatomic, strong) AVPlayerLayer* playerLayer;
@property (nonatomic, assign) float speed;
@property (nonatomic, assign) BOOL paused;
@end

@implementation WeLayerdVideoSlot
- (void)teardown {
    if (self.player) {
        [self.player pause];
        [self.player removeAllItems];
    }
    if (self.looper) {
        [self.looper disableLooping];
    }
    if (self.playerLayer) {
        [self.playerLayer removeFromSuperlayer];
    }
    self.looper = nil;
    self.player = nil;
    self.playerLayer = nil;
}
@end

static NSString* const kWeWebBridgeInitScript = @R"JS(
(function() {
  if (window.__weweb_installed) return;
  window.__weweb_installed = true;

  var audioListeners = [];
  window.wallpaperRegisterAudioListener = function(cb) {
    if (typeof cb === 'function' && audioListeners.indexOf(cb) === -1) {
      audioListeners.push(cb);
    }
  };
  window.wallpaperRemoveAudioListener = function(cb) {
    var idx = audioListeners.indexOf(cb);
    if (idx !== -1) audioListeners.splice(idx, 1);
  };
  window.__weweb_pushAudio = function(samples) {
    for (var i = 0; i < audioListeners.length; i++) {
      try { audioListeners[i](samples); } catch (e) {}
    }
  };

  var mediaBuckets = { status: [], properties: [], playback: [], thumbnail: [], timeline: [] };
  var mediaLatest = {};
  function regMedia(type, cb) {
    if (typeof cb !== 'function') return;
    mediaBuckets[type].push(cb);
    if (mediaLatest[type] !== undefined) {
      try { cb(mediaLatest[type]); } catch (e) {}
    }
  }
  window.wallpaperRegisterMediaStatusListener = function(cb) { regMedia('status', cb); };
  window.wallpaperRegisterMediaPropertiesListener = function(cb) { regMedia('properties', cb); };
  window.wallpaperRegisterMediaPlaybackListener = function(cb) { regMedia('playback', cb); };
  window.wallpaperRegisterMediaThumbnailListener = function(cb) { regMedia('thumbnail', cb); };
  window.wallpaperRegisterMediaTimelineListener = function(cb) { regMedia('timeline', cb); };
  window.__weweb_pushMedia = function(type, payload) {
    if (!mediaBuckets[type]) return;
    mediaLatest[type] = payload;
    var list = mediaBuckets[type];
    for (var i = 0; i < list.length; i++) {
      try { list[i](payload); } catch (e) {}
    }
  };

  var pendingUserProps = null;
  var pendingGeneralProps = null;
  var currentListener = window.wallpaperPropertyListener;
  function flushListener(listener) {
    if (typeof listener !== 'object' || listener === null) return;
    if (pendingGeneralProps !== null && typeof listener.applyGeneralProperties === 'function') {
      try { listener.applyGeneralProperties(pendingGeneralProps); } catch (e) {}
    }
    if (pendingUserProps !== null && typeof listener.applyUserProperties === 'function') {
      try { listener.applyUserProperties(pendingUserProps); } catch (e) {}
    }
  }
  try {
    Object.defineProperty(window, 'wallpaperPropertyListener', {
      configurable: true,
      enumerable: true,
      get: function() { return currentListener; },
      set: function(val) {
        currentListener = val;
        flushListener(val);
      }
    });
  } catch (e) {}

  window.__weweb_applyUserProperties = function(props) {
    pendingUserProps = props;
    flushListener(window.wallpaperPropertyListener);
  };
  window.__weweb_applyGeneralProperties = function(props) {
    pendingGeneralProps = props;
    flushListener(window.wallpaperPropertyListener);
  };
  window.__weweb_setPaused = function(paused) {
    var listener = window.wallpaperPropertyListener;
    if (listener && typeof listener.setPaused === 'function') {
      try { listener.setPaused(!!paused); } catch (e) {}
    }
    var media = document.querySelectorAll('video, audio');
    for (var i = 0; i < media.length; i++) {
      try {
        if (paused) media[i].pause();
        else if (media[i].autoplay) media[i].play().catch(function(){});
      } catch (e) {}
    }
  };
  window.__weweb_setAudio = function(muted, volume) {
    var media = document.querySelectorAll('video, audio');
    for (var i = 0; i < media.length; i++) {
      try {
        media[i].muted = !!muted;
        media[i].volume = Math.max(0, Math.min(1, volume));
      } catch (e) {}
    }
  };
})();
)JS";

@interface WeLayerdWebSlot : NSObject <WKNavigationDelegate>
@property (nonatomic, strong) WKWebView* webView;
@property (nonatomic, weak) NSWindow* window;
@property (nonatomic, strong) NSView* previousContentView;
@property (nonatomic, copy) NSString* pendingPropsJson;
@property (nonatomic, assign) BOOL muted;
@property (nonatomic, assign) float volume;
@property (nonatomic, assign) BOOL paused;
@end

@implementation WeLayerdWebSlot
- (void)applyPendingState {
    if (!self.webView) return;
    if (self.pendingPropsJson.length > 0) {
        NSString* safeJson = escape_js_line_separators_ns(self.pendingPropsJson);
        NSString* js = [NSString stringWithFormat:
            @"window.__weweb_applyUserProperties && window.__weweb_applyUserProperties(%@);",
            safeJson];
        [self.webView evaluateJavaScript:js completionHandler:nil];
    }
    char volBuf[24];
    format_c_float(volBuf, sizeof(volBuf), "%.3f", static_cast<double>(self.volume));
    NSString* audioJs = [NSString stringWithFormat:
        @"window.__weweb_setAudio && window.__weweb_setAudio(%s, %s);",
        self.muted ? "true" : "false",
        volBuf];
    [self.webView evaluateJavaScript:audioJs completionHandler:nil];
    if (self.paused) {
        [self.webView evaluateJavaScript:@"window.__weweb_setPaused && window.__weweb_setPaused(true);"
                       completionHandler:nil];
    }
}

- (void)webView:(WKWebView*)webView didFinishNavigation:(WKNavigation*)navigation {
    [self applyPendingState];
}

- (void)webView:(WKWebView*)webView
    didFailProvisionalNavigation:(WKNavigation*)navigation
                       withError:(NSError*)error {
    std::fprintf(stderr, "we_macos_web: didFailProvisionalNavigation: %s\n",
                 error ? [[error localizedDescription] UTF8String] : "unknown");
}

- (void)webView:(WKWebView*)webView
    didFailNavigation:(WKNavigation*)navigation
            withError:(NSError*)error {
    std::fprintf(stderr, "we_macos_web: didFailNavigation: %s\n",
                 error ? [[error localizedDescription] UTF8String] : "unknown");
}

- (void)teardown {
    if (self.webView) {
        self.webView.navigationDelegate = nil;
        [self.webView stopLoading];
        if (self.window && self.previousContentView) {
            [self.window setContentView:self.previousContentView];
        } else {
            [self.webView removeFromSuperview];
        }
    }
    self.webView = nil;
    self.previousContentView = nil;
}
@end

@interface WeLayerdMacosDelegate : NSObject <NSApplicationDelegate>
@property (nonatomic, strong) NSMutableArray<NSWindow*>* windows;
@property (nonatomic, strong) NSMutableArray<CAMetalLayer*>* layers;
@property (nonatomic, strong) NSMutableDictionary<NSNumber*, WeLayerdVideoSlot*>* videoSlots;
@property (nonatomic, strong) NSMutableDictionary<NSNumber*, WeLayerdWebSlot*>* webSlots;
@property (nonatomic, strong) NSTimer* timer;
@property (nonatomic, assign) double renderScale;
@property (nonatomic, assign) double tickIntervalSecs;
@property (nonatomic, assign) WeMacosOnStartFn onStart;
@property (nonatomic, assign) WeMacosOnTickFn onTick;
@property (nonatomic, assign) WeMacosOnStopFn onStop;
@property (nonatomic, assign) void* userdata;
@property (nonatomic, assign) BOOL screenAsleep;
@property (nonatomic, assign) BOOL sessionInactive;
@property (nonatomic, assign) BOOL screensChanged;
@property (nonatomic, assign) uint32_t tickCounter;
@property (nonatomic, assign) uint64_t cachedOccludedMask;
@property (nonatomic, assign) std::vector<CGDirectDisplayID> displayIds;
@property (nonatomic, assign) BOOL started;
@property (nonatomic, assign) BOOL stopped;
@end

static BOOL g_app_did_finish_launching = NO;
static __weak WeLayerdMacosDelegate* g_active_delegate = nil;

@implementation WeLayerdMacosDelegate

- (void)applicationDidFinishLaunching:(NSNotification*)notification {
    g_app_did_finish_launching = YES;
    [self startSession];
}

- (void)startSession {
    if (self.started) return;
    self.started = YES;
    self.stopped = NO;
    g_active_delegate = self;
    self.windows = [NSMutableArray array];
    self.layers = [NSMutableArray array];
    self.videoSlots = [NSMutableDictionary dictionary];
    self.webSlots = [NSMutableDictionary dictionary];
    self.screenAsleep = NO;
    self.sessionInactive = NO;
    self.screensChanged = NO;
    self.tickCounter = 0;
    self.cachedOccludedMask = 0;

    NSArray<NSScreen*>* screens = [NSScreen screens];
    std::vector<WeMacosSurfaceInfo> surfaces;
    surfaces.reserve(screens.count);
    std::vector<CGDirectDisplayID> dids;
    dids.reserve(screens.count);

    for (NSScreen* screen in screens) {
        WeMacosSurfaceInfo info {};
        if (!fill_output_name(screen, &info.display_id, info.name)) continue;
        NSRect frame = screen.frame;
        double scale = self.renderScale > 0.0
            ? self.renderScale
            : std::clamp<double>(screen.backingScaleFactor, 1.0, 2.0);
        uint32_t renderW = (uint32_t)(std::llround(frame.size.width * scale) & ~1LL);
        uint32_t renderH = (uint32_t)(std::llround(frame.size.height * scale) & ~1LL);
        if (renderW < 2) renderW = 2;
        if (renderH < 2) renderH = 2;

        NSWindow* win = [[NSWindow alloc]
            initWithContentRect:frame
                      styleMask:NSWindowStyleMaskBorderless
                        backing:NSBackingStoreBuffered
                          defer:NO
                         screen:screen];
        [win setReleasedWhenClosed:NO];
        [win setLevel:(CGWindowLevelForKey(kCGDesktopWindowLevelKey) + 1)];
        [win setCollectionBehavior:
            NSWindowCollectionBehaviorCanJoinAllSpaces |
            NSWindowCollectionBehaviorStationary |
            NSWindowCollectionBehaviorIgnoresCycle];
        [win setIgnoresMouseEvents:YES];
        [win setOpaque:YES];
        [win setHasShadow:NO];
        [win setBackgroundColor:[NSColor blackColor]];

        WeLayerdMetalView* view = [[WeLayerdMetalView alloc]
            initWithFrame:NSMakeRect(0, 0, frame.size.width, frame.size.height)];
        view.wantsLayer = YES;
        CAMetalLayer* layer = (CAMetalLayer*)view.layer;
        layer.contentsScale = scale;
        layer.drawableSize = CGSizeMake(renderW, renderH);
        layer.opaque = YES;
        layer.displaySyncEnabled = YES;

        [win setContentView:view];
        [win orderFrontRegardless];

        [self.windows addObject:win];
        [self.layers addObject:layer];

        dids.push_back(info.display_id);
        info.metal_layer = (__bridge void*)layer;
        info.render_width = renderW;
        info.render_height = renderH;
        info.logical_x = frame.origin.x;
        info.logical_y = frame.origin.y;
        info.logical_width = frame.size.width;
        info.logical_height = frame.size.height;
        surfaces.push_back(info);
    }
    self.displayIds = std::move(dids);

    NSNotificationCenter* wsnc = [[NSWorkspace sharedWorkspace] notificationCenter];
    [wsnc addObserver:self selector:@selector(onScreenSleep:)
                 name:NSWorkspaceScreensDidSleepNotification object:nil];
    [wsnc addObserver:self selector:@selector(onScreenWake:)
                 name:NSWorkspaceScreensDidWakeNotification object:nil];
    [wsnc addObserver:self selector:@selector(onSessionResign:)
                 name:NSWorkspaceSessionDidResignActiveNotification object:nil];
    [wsnc addObserver:self selector:@selector(onSessionActive:)
                 name:NSWorkspaceSessionDidBecomeActiveNotification object:nil];
    [[NSNotificationCenter defaultCenter]
        addObserver:self
           selector:@selector(onScreenParametersChanged:)
               name:NSApplicationDidChangeScreenParametersNotification
             object:nil];

    if (self.onStart) {
        self.onStart(surfaces.data(), (uint32_t)surfaces.size(), self.userdata);
    }

    double interval = self.tickIntervalSecs > 0.005 ? self.tickIntervalSecs : (1.0 / 30.0);
    self.timer = [NSTimer scheduledTimerWithTimeInterval:interval
                                                  target:self
                                                selector:@selector(onTimerTick:)
                                                userInfo:nil
                                                 repeats:YES];
    [[NSRunLoop currentRunLoop] addTimer:self.timer forMode:NSRunLoopCommonModes];
}

- (void)onScreenSleep:(NSNotification*)n { self.screenAsleep = YES; }
- (void)onScreenWake:(NSNotification*)n { self.screenAsleep = NO; }
- (void)onSessionResign:(NSNotification*)n { self.sessionInactive = YES; }
- (void)onSessionActive:(NSNotification*)n { self.sessionInactive = NO; }
- (void)onScreenParametersChanged:(NSNotification*)n { self.screensChanged = YES; }

- (uint64_t)computeOccludedMask {
    if (self.displayIds.empty()) return 0;
    CFArrayRef list = CGWindowListCopyWindowInfo(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
        kCGNullWindowID);
    if (!list) return 0;

    pid_t selfPid = getpid();
    uint64_t mask = 0;
    size_t n = std::min<size_t>(self.displayIds.size(), 64);
    std::vector<CGRect> dbounds(n);
    std::vector<double> dareas(n);
    for (size_t i = 0; i < n; ++i) {
        dbounds[i] = CGDisplayBounds(self.displayIds[i]);
        dareas[i] = dbounds[i].size.width * dbounds[i].size.height;
    }

    CFIndex count = CFArrayGetCount(list);
    for (CFIndex i = 0; i < count; ++i) {
        NSDictionary* info = (__bridge NSDictionary*)CFArrayGetValueAtIndex(list, i);
        NSNumber* layer = info[(id)kCGWindowLayer];
        if (!layer || [layer intValue] != 0) continue;
        NSNumber* pid = info[(id)kCGWindowOwnerPID];
        if (pid && [pid intValue] == selfPid) continue;
        NSNumber* alpha = info[(id)kCGWindowAlpha];
        if (alpha && [alpha doubleValue] < 0.9) continue;
        NSDictionary* boundsDict = info[(id)kCGWindowBounds];
        CGRect wb = CGRectZero;
        if (!boundsDict || !CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)boundsDict, &wb)) {
            continue;
        }
        for (size_t d = 0; d < n; ++d) {
            if ((mask & (1ULL << d)) != 0 || dareas[d] <= 1.0) continue;
            CGRect inter = CGRectIntersection(dbounds[d], wb);
            if (!CGRectIsNull(inter)) {
                double ratio = (inter.size.width * inter.size.height) / dareas[d];
                if (ratio >= 0.90) {
                    mask |= (1ULL << d);
                }
            }
        }
    }
    CFRelease(list);
    return mask;
}

- (void)onTimerTick:(NSTimer*)timer {
    if (self.stopped) return;
    if ((self.tickCounter++ % 15) == 0) {
        self.cachedOccludedMask = [self computeOccludedMask];
    }
    NSPoint mouse = [NSEvent mouseLocation];
    WeMacosTickState st {};
    st.mouse_x = mouse.x;
    st.mouse_y = mouse.y;
    st.occluded_mask = self.cachedOccludedMask;
    st.screen_asleep = self.screenAsleep ? 1 : 0;
    st.session_inactive = self.sessionInactive ? 1 : 0;
    st.screens_changed = self.screensChanged ? 1 : 0;
    self.screensChanged = NO;

    if (self.onTick) {
        int32_t keepRunning = self.onTick(&st, self.userdata);
        if (keepRunning == 0) {
            [self shutdown];
        }
    }
}

- (void)shutdown {
    if (self.stopped) return;
    self.stopped = YES;
    [[[NSWorkspace sharedWorkspace] notificationCenter] removeObserver:self];
    [[NSNotificationCenter defaultCenter] removeObserver:self];
    [self.timer invalidate];
    self.timer = nil;
    if (self.onStop) {
        self.onStop(self.userdata);
        self.onStop = nullptr;
    }
    for (WeLayerdVideoSlot* slot in self.videoSlots.allValues) {
        [slot teardown];
    }
    [self.videoSlots removeAllObjects];
    for (WeLayerdWebSlot* slot in self.webSlots.allValues) {
        [slot teardown];
    }
    [self.webSlots removeAllObjects];
    for (NSWindow* win in self.windows) {
        [win orderOut:nil];
        [win close];
    }
    [self.windows removeAllObjects];
    [self.layers removeAllObjects];
    if (g_active_delegate == self) {
        g_active_delegate = nil;
    }
    [NSApp stop:nil];
    // Post a dummy event so [NSApp run] wakes up immediately.
    NSEvent* dummy = [NSEvent otherEventWithType:NSEventTypeApplicationDefined
                                        location:NSZeroPoint
                                   modifierFlags:0
                                       timestamp:0
                                    windowNumber:0
                                         context:nil
                                         subtype:0
                                           data1:0
                                           data2:0];
    [NSApp postEvent:dummy atStart:YES];
}

- (void)applicationWillTerminate:(NSNotification*)notification {
    [self shutdown];
}

@end

extern "C" void we_macos_app_run(double render_scale,
                                 double tick_interval_secs,
                                 WeMacosOnStartFn on_start,
                                 WeMacosOnTickFn on_tick,
                                 WeMacosOnStopFn on_stop,
                                 void* userdata) {
    @autoreleasepool {
        NSApplication* app = [NSApplication sharedApplication];
        [app setActivationPolicy:NSApplicationActivationPolicyAccessory];
        WeLayerdMacosDelegate* delegate = [[WeLayerdMacosDelegate alloc] init];
        delegate.renderScale = render_scale;
        delegate.tickIntervalSecs = tick_interval_secs;
        delegate.onStart = on_start;
        delegate.onTick = on_tick;
        delegate.onStop = on_stop;
        delegate.userdata = userdata;
        [app setDelegate:delegate];
        if (g_app_did_finish_launching) {
            [delegate startSession];
        }
        [app run];
        [delegate shutdown];
        [app setDelegate:nil];
    }
}

extern "C" {

uint32_t we_macos_window_id(uint32_t output_idx) {
    WeLayerdMacosDelegate* d = g_active_delegate;
    if (!d || output_idx >= d.windows.count) return 0;
    NSWindow* win = d.windows[output_idx];
    return (uint32_t)win.windowNumber;
}

int32_t we_macos_video_attach(uint32_t output_idx,
                              const char* file_path,
                              float volume,
                              uint8_t muted,
                              float speed,
                              int32_t fill_mode) {
    @autoreleasepool {
        WeLayerdMacosDelegate* d = g_active_delegate;
        if (!d || output_idx >= d.windows.count || file_path == nullptr) return -1;
        NSNumber* key = @(output_idx);
        WeLayerdVideoSlot* prev = d.videoSlots[key];
        if (prev) {
            [prev teardown];
            [d.videoSlots removeObjectForKey:key];
        }
        NSString* pathStr = [NSString stringWithUTF8String:file_path];
        if (!pathStr || ![[NSFileManager defaultManager] fileExistsAtPath:pathStr]) {
            return -2;
        }
        NSURL* url = [NSURL fileURLWithPath:pathStr];
        AVPlayerItem* item = [AVPlayerItem playerItemWithURL:url];
        if (!item) return -3;

        AVQueuePlayer* player = [AVQueuePlayer queuePlayerWithItems:@[]];
        AVPlayerLooper* looper = [AVPlayerLooper playerLooperWithPlayer:player templateItem:item];
        player.actionAtItemEnd = AVPlayerActionAtItemEndNone;
        player.volume = std::clamp(volume, 0.0f, 1.0f);
        player.muted = (muted != 0);

        NSWindow* win = d.windows[output_idx];
        NSView* view = win.contentView;
        AVPlayerLayer* playerLayer = [AVPlayerLayer playerLayerWithPlayer:player];
        playerLayer.frame = view.bounds;
        playerLayer.autoresizingMask = kCALayerWidthSizable | kCALayerHeightSizable;
        playerLayer.videoGravity = gravity_for_fill_mode(fill_mode);
        playerLayer.backgroundColor = CGColorGetConstantColor(kCGColorBlack);
        [view.layer addSublayer:playerLayer];

        float rate = speed > 0.01f ? speed : 1.0f;
        [player play];
        player.rate = rate;

        WeLayerdVideoSlot* slot = [[WeLayerdVideoSlot alloc] init];
        slot.player = player;
        slot.looper = looper;
        slot.playerLayer = playerLayer;
        slot.speed = rate;
        slot.paused = NO;
        d.videoSlots[key] = slot;
        return 0;
    }
}

void we_macos_video_update(uint32_t output_idx,
                           float volume,
                           uint8_t muted,
                           float speed,
                           int32_t fill_mode) {
    @autoreleasepool {
        WeLayerdMacosDelegate* d = g_active_delegate;
        if (!d) return;
        WeLayerdVideoSlot* slot = d.videoSlots[@(output_idx)];
        if (!slot || !slot.player) return;
        slot.player.volume = std::clamp(volume, 0.0f, 1.0f);
        slot.player.muted = (muted != 0);
        slot.speed = speed > 0.01f ? speed : 1.0f;
        if (!slot.paused) {
            slot.player.rate = slot.speed;
        }
        if (slot.playerLayer) {
            slot.playerLayer.videoGravity = gravity_for_fill_mode(fill_mode);
        }
    }
}

void we_macos_video_set_paused(uint32_t output_idx, uint8_t paused) {
    @autoreleasepool {
        WeLayerdMacosDelegate* d = g_active_delegate;
        if (!d) return;
        WeLayerdVideoSlot* slot = d.videoSlots[@(output_idx)];
        if (!slot || !slot.player) return;
        slot.paused = (paused != 0);
        if (slot.paused) {
            [slot.player pause];
        } else {
            [slot.player play];
            slot.player.rate = slot.speed > 0.01f ? slot.speed : 1.0f;
        }
    }
}

void we_macos_video_detach(uint32_t output_idx) {
    @autoreleasepool {
        WeLayerdMacosDelegate* d = g_active_delegate;
        if (!d) return;
        NSNumber* key = @(output_idx);
        WeLayerdVideoSlot* slot = d.videoSlots[key];
        if (slot) {
            [slot teardown];
            [d.videoSlots removeObjectForKey:key];
        }
    }
}

int32_t we_macos_web_attach(uint32_t output_idx,
                            const char* html_path,
                            const char* dir_path,
                            const char* initial_props_json,
                            uint8_t muted,
                            float volume) {
    @autoreleasepool {
        WeLayerdMacosDelegate* d = g_active_delegate;
        if (!d || output_idx >= d.windows.count || html_path == nullptr || dir_path == nullptr) {
            return -1;
        }
        NSNumber* key = @(output_idx);
        WeLayerdWebSlot* prev = d.webSlots[key];
        if (prev) {
            [prev teardown];
            [d.webSlots removeObjectForKey:key];
        }
        NSString* htmlStr = [NSString stringWithUTF8String:html_path];
        NSString* dirStr = [NSString stringWithUTF8String:dir_path];
        if (!htmlStr || !dirStr || ![[NSFileManager defaultManager] fileExistsAtPath:htmlStr]) {
            return -2;
        }

        WKWebViewConfiguration* config = [[WKWebViewConfiguration alloc] init];
        config.mediaTypesRequiringUserActionForPlayback = WKAudiovisualMediaTypeNone;
        @try {
            [config.preferences setValue:@YES forKey:@"allowFileAccessFromFileURLs"];
            [config setValue:@YES forKey:@"allowUniversalAccessFromFileURLs"];
        } @catch (NSException*) {}

        WKUserContentController* ucc = [[WKUserContentController alloc] init];
        WKUserScript* initScript = [[WKUserScript alloc]
              initWithSource:kWeWebBridgeInitScript
               injectionTime:WKUserScriptInjectionTimeAtDocumentStart
            forMainFrameOnly:NO];
        [ucc addUserScript:initScript];
        config.userContentController = ucc;

        NSWindow* win = d.windows[output_idx];
        NSView* prevView = win.contentView;
        NSRect contentRect = prevView ? prevView.frame : NSMakeRect(0, 0, win.frame.size.width, win.frame.size.height);
        WKWebView* webView = [[WKWebView alloc] initWithFrame:contentRect
                                                configuration:config];
        webView.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;

        WeLayerdWebSlot* slot = [[WeLayerdWebSlot alloc] init];
        slot.webView = webView;
        slot.window = win;
        slot.previousContentView = prevView;
        slot.muted = (muted != 0);
        slot.volume = std::clamp(volume, 0.0f, 1.0f);
        slot.paused = NO;
        if (initial_props_json != nullptr && initial_props_json[0] != '\0') {
            slot.pendingPropsJson = [NSString stringWithUTF8String:initial_props_json];
        }
        webView.navigationDelegate = slot;
        [win setContentView:webView];

        NSURL* htmlURL = [NSURL fileURLWithPath:htmlStr];
        NSURL* dirURL = [NSURL fileURLWithPath:dirStr isDirectory:YES];
        [webView loadFileURL:htmlURL allowingReadAccessToURL:dirURL];

        d.webSlots[key] = slot;
        return 0;
    }
}

void we_macos_web_push_audio(uint32_t output_idx, const float* samples, uint32_t count) {
    @autoreleasepool {
        WeLayerdMacosDelegate* d = g_active_delegate;
        if (!d || samples == nullptr || count == 0) return;
        WeLayerdWebSlot* slot = d.webSlots[@(output_idx)];
        if (!slot || !slot.webView || slot.paused) return;

        std::string js;
        js.reserve(count * 6 + 64);
        js += "window.__weweb_pushAudio&&window.__weweb_pushAudio([";
        char num[24];
        for (uint32_t i = 0; i < count; ++i) {
            if (i > 0) js.push_back(',');
            float v = std::isfinite(samples[i]) ? std::clamp(samples[i], 0.0f, 1.0f) : 0.0f;
            int len = format_c_float(num, sizeof(num), "%.3f", static_cast<double>(v));
            if (len > 0) js.append(num, static_cast<size_t>(len));
        }
        js += "]);";
        NSString* nsJs = [[NSString alloc] initWithBytes:js.data()
                                                  length:js.size()
                                                encoding:NSUTF8StringEncoding];
        if (nsJs) {
            [slot.webView evaluateJavaScript:nsJs completionHandler:nil];
        }
    }
}

void we_macos_web_apply_properties(uint32_t output_idx, const char* props_json) {
    @autoreleasepool {
        WeLayerdMacosDelegate* d = g_active_delegate;
        if (!d || props_json == nullptr || props_json[0] == '\0') return;
        WeLayerdWebSlot* slot = d.webSlots[@(output_idx)];
        if (!slot || !slot.webView) return;
        NSString* json = [NSString stringWithUTF8String:props_json];
        if (!json) return;
        NSString* safeJson = escape_js_line_separators_ns(json);
        slot.pendingPropsJson = safeJson;
        NSString* js = [NSString stringWithFormat:
            @"window.__weweb_applyUserProperties && window.__weweb_applyUserProperties(%@);",
            safeJson];
        [slot.webView evaluateJavaScript:js completionHandler:nil];
    }
}

void we_macos_web_set_paused(uint32_t output_idx, uint8_t paused) {
    @autoreleasepool {
        WeLayerdMacosDelegate* d = g_active_delegate;
        if (!d) return;
        WeLayerdWebSlot* slot = d.webSlots[@(output_idx)];
        if (!slot || !slot.webView) return;
        slot.paused = (paused != 0);
        NSString* js = [NSString stringWithFormat:
            @"window.__weweb_setPaused && window.__weweb_setPaused(%s);",
            slot.paused ? "true" : "false"];
        [slot.webView evaluateJavaScript:js completionHandler:nil];
    }
}

void we_macos_web_set_audio(uint32_t output_idx, uint8_t muted, float volume) {
    @autoreleasepool {
        WeLayerdMacosDelegate* d = g_active_delegate;
        if (!d) return;
        WeLayerdWebSlot* slot = d.webSlots[@(output_idx)];
        if (!slot || !slot.webView) return;
        slot.muted = (muted != 0);
        slot.volume = std::clamp(volume, 0.0f, 1.0f);
        char volBuf[24];
        format_c_float(volBuf, sizeof(volBuf), "%.3f", static_cast<double>(slot.volume));
        NSString* js = [NSString stringWithFormat:
            @"window.__weweb_setAudio && window.__weweb_setAudio(%s, %s);",
            slot.muted ? "true" : "false",
            volBuf];
        [slot.webView evaluateJavaScript:js completionHandler:nil];
    }
}

void we_macos_web_pointer_move(uint32_t output_idx, double x_norm, double y_norm) {
    @autoreleasepool {
        WeLayerdMacosDelegate* d = g_active_delegate;
        if (!d) return;
        WeLayerdWebSlot* slot = d.webSlots[@(output_idx)];
        if (!slot || !slot.webView || slot.paused) return;
        char xBuf[24];
        char yBuf[24];
        format_c_float(xBuf, sizeof(xBuf), "%.4f", std::isfinite(x_norm) ? x_norm : 0.0);
        format_c_float(yBuf, sizeof(yBuf), "%.4f", std::isfinite(y_norm) ? y_norm : 0.0);
        NSString* js = [NSString stringWithFormat:
            @"(function(){var x=window.innerWidth*%s,y=window.innerHeight*%s;"
             "var el=document.elementFromPoint(x,y)||document;"
             "el.dispatchEvent(new MouseEvent('mousemove',{clientX:x,clientY:y,bubbles:true}));})();",
            xBuf, yBuf];
        [slot.webView evaluateJavaScript:js completionHandler:nil];
    }
}

void we_macos_web_detach(uint32_t output_idx) {
    @autoreleasepool {
        WeLayerdMacosDelegate* d = g_active_delegate;
        if (!d) return;
        NSNumber* key = @(output_idx);
        WeLayerdWebSlot* slot = d.webSlots[key];
        if (slot) {
            [slot teardown];
            [d.webSlots removeObjectForKey:key];
        }
    }
}

} // extern "C"
