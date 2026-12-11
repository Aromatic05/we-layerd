#import <Cocoa/Cocoa.h>
#import <CoreGraphics/CoreGraphics.h>
#import <QuartzCore/CAMetalLayer.h>
#import <QuartzCore/QuartzCore.h>

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <string>
#include <vector>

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

static void fill_output_name(CGDirectDisplayID /*display_id*/,
                             NSScreen* screen,
                             uint32_t index,
                             char out_name[128]) {
    std::string label;
    if (screen != nil) {
        if (@available(macOS 10.15, *)) {
            NSString* localized = screen.localizedName;
            if (localized != nil && localized.length > 0) {
                label = [localized UTF8String];
            }
        }
    }
    if (label.empty()) {
        char buf[64];
        std::snprintf(buf, sizeof(buf), "Display-%u", index + 1);
        label = buf;
    }
    std::snprintf(out_name, 128, "%s", label.c_str());
}

uint32_t we_macos_enumerate_outputs(WeMacosOutputInfo* out_buf, uint32_t capacity) {
    @autoreleasepool {
        CGDirectDisplayID displays[32];
        uint32_t display_count = 0;
        if (CGGetActiveDisplayList(32, displays, &display_count) != kCGErrorSuccess) {
            return 0;
        }
        NSArray<NSScreen*>* screens = [NSScreen screens];
        uint32_t written = 0;
        for (uint32_t i = 0; i < display_count && written < capacity; ++i) {
            CGDirectDisplayID did = displays[i];
            CGRect bounds = CGDisplayBounds(did);
            size_t pw = CGDisplayPixelsWide(did);
            size_t ph = CGDisplayPixelsHigh(did);

            NSScreen* matched = nil;
            for (NSScreen* s in screens) {
                NSNumber* num = s.deviceDescription[@"NSScreenNumber"];
                if (num != nil && (CGDirectDisplayID)[num unsignedIntValue] == did) {
                    matched = s;
                    break;
                }
            }
            double scale = matched != nil ? matched.backingScaleFactor : 1.0;
            if (pw == 0) pw = (size_t)std::llround(bounds.size.width * scale);
            if (ph == 0) ph = (size_t)std::llround(bounds.size.height * scale);

            WeMacosOutputInfo info {};
            info.display_id = did;
            info.pixel_width = (uint32_t)pw;
            info.pixel_height = (uint32_t)ph;
            info.logical_x = bounds.origin.x;
            info.logical_y = bounds.origin.y;
            info.logical_width = bounds.size.width;
            info.logical_height = bounds.size.height;
            info.backing_scale = scale;
            fill_output_name(did, matched, i, info.name);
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

@interface WeLayerdMacosDelegate : NSObject <NSApplicationDelegate>
@property (nonatomic, strong) NSMutableArray<NSWindow*>* windows;
@property (nonatomic, strong) NSMutableArray<CAMetalLayer*>* layers;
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

@implementation WeLayerdMacosDelegate

- (void)applicationDidFinishLaunching:(NSNotification*)notification {
    g_app_did_finish_launching = YES;
    [self startSession];
}

- (void)startSession {
    if (self.started) return;
    self.started = YES;
    self.stopped = NO;
    self.windows = [NSMutableArray array];
    self.layers = [NSMutableArray array];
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

    double scale = self.renderScale > 0.0 ? self.renderScale : 1.0;
    uint32_t idx = 0;
    for (NSScreen* screen in screens) {
        NSRect frame = screen.frame;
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
        [win orderBack:nil];
        [win makeKeyAndOrderFront:nil];
        [win orderBack:nil];

        [self.windows addObject:win];
        [self.layers addObject:layer];

        NSNumber* num = screen.deviceDescription[@"NSScreenNumber"];
        CGDirectDisplayID did = num != nil ? (CGDirectDisplayID)[num unsignedIntValue] : idx;
        dids.push_back(did);

        WeMacosSurfaceInfo info {};
        info.display_id = did;
        info.metal_layer = (__bridge void*)layer;
        info.render_width = renderW;
        info.render_height = renderH;
        info.logical_x = frame.origin.x;
        info.logical_y = frame.origin.y;
        info.logical_width = frame.size.width;
        info.logical_height = frame.size.height;
        fill_output_name(did, screen, idx, info.name);
        surfaces.push_back(info);
        ++idx;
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
    for (NSWindow* win in self.windows) {
        [win orderOut:nil];
        [win close];
    }
    [self.windows removeAllObjects];
    [self.layers removeAllObjects];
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
