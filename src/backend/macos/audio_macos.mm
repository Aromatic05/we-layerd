#import <CoreAudio/AudioHardware.h>
#import <CoreAudio/AudioHardwareTapping.h>
#import <CoreAudio/CATapDescription.h>
#import <Foundation/Foundation.h>

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <deque>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

namespace {

constexpr size_t kMaxBufferedFloats = 48000 * 2 / 4; // ~250ms stereo @ 48kHz

struct MacosAudioTapImpl : std::enable_shared_from_this<MacosAudioTapImpl> {
    std::mutex state_mutex;
    AudioObjectID tap_id { kAudioObjectUnknown };
    AudioObjectID aggregate_device_id { kAudioObjectUnknown };
    AudioDeviceIOProcID io_proc_id { nullptr };

    std::atomic<int32_t> state { 0 }; // 0 = pending, 1 = ready, -1 = error
    std::atomic<uint32_t> sample_rate { 48000 };
    std::atomic<bool> running { false };
    std::atomic<bool> cancelled { false };

    uint32_t channels { 2 };
    bool is_non_interleaved { false };

    std::mutex err_mutex;
    std::string error_message;

    std::mutex pcm_mutex;
    std::deque<float> pcm_ring;
    std::vector<float> scratch_stereo;

    void SetError(std::string msg) {
        {
            std::lock_guard<std::mutex> lock(err_mutex);
            error_message = std::move(msg);
        }
        state.store(-1, std::memory_order_release);
    }

    void PushStereoFrames(const float* stereo_data, size_t float_count) {
        if (stereo_data == nullptr || float_count < 2) return;
        std::lock_guard<std::mutex> lock(pcm_mutex);
        if (float_count >= kMaxBufferedFloats) {
            pcm_ring.clear();
            size_t offset = (float_count - kMaxBufferedFloats) & ~size_t(1);
            pcm_ring.insert(pcm_ring.end(), stereo_data + offset, stereo_data + float_count);
            return;
        }
        size_t total = pcm_ring.size() + float_count;
        if (total > kMaxBufferedFloats) {
            size_t drop = (total - kMaxBufferedFloats + 1) & ~size_t(1);
            if (drop >= pcm_ring.size()) {
                pcm_ring.clear();
            } else {
                pcm_ring.erase(pcm_ring.begin(), pcm_ring.begin() + static_cast<ptrdiff_t>(drop));
            }
        }
        pcm_ring.insert(pcm_ring.end(), stereo_data, stereo_data + float_count);
    }

    static OSStatus IoProc(AudioObjectID /*inDevice*/,
                           const AudioTimeStamp* /*inNow*/,
                           const AudioBufferList* inInputData,
                           const AudioTimeStamp* /*inInputTime*/,
                           AudioBufferList* /*outOutputData*/,
                           const AudioTimeStamp* /*inOutputTime*/,
                           void* inClientData) {
        auto* self = static_cast<MacosAudioTapImpl*>(inClientData);
        if (self == nullptr || !self->running.load(std::memory_order_acquire) ||
            inInputData == nullptr || inInputData->mNumberBuffers == 0) {
            return noErr;
        }

        if (inInputData->mNumberBuffers == 1) {
            const AudioBuffer& buf = inInputData->mBuffers[0];
            if (buf.mData == nullptr || buf.mDataByteSize == 0 || buf.mNumberChannels == 0) {
                return noErr;
            }
            const uint32_t ch = buf.mNumberChannels;
            const uint32_t frames = buf.mDataByteSize / (static_cast<uint32_t>(sizeof(float)) * ch);
            if (frames == 0) return noErr;
            const auto* src = static_cast<const float*>(buf.mData);
            if (ch == 2) {
                self->PushStereoFrames(src, static_cast<size_t>(frames) * 2);
            } else {
                self->scratch_stereo.resize(static_cast<size_t>(frames) * 2);
                for (uint32_t i = 0; i < frames; ++i) {
                    float l = src[static_cast<size_t>(i) * ch];
                    float r = ch > 1 ? src[static_cast<size_t>(i) * ch + 1] : l;
                    self->scratch_stereo[static_cast<size_t>(i) * 2] = l;
                    self->scratch_stereo[static_cast<size_t>(i) * 2 + 1] = r;
                }
                self->PushStereoFrames(self->scratch_stereo.data(), self->scratch_stereo.size());
            }
        } else {
            const uint32_t nbufs = inInputData->mNumberBuffers;
            const AudioBuffer& buf0 = inInputData->mBuffers[0];
            if (buf0.mData == nullptr || buf0.mDataByteSize == 0) return noErr;
            const uint32_t frames = buf0.mDataByteSize / static_cast<uint32_t>(sizeof(float));
            if (frames == 0) return noErr;
            const auto* left = static_cast<const float*>(buf0.mData);
            const auto* right = (nbufs > 1 && inInputData->mBuffers[1].mData != nullptr)
                                    ? static_cast<const float*>(inInputData->mBuffers[1].mData)
                                    : left;
            self->scratch_stereo.resize(static_cast<size_t>(frames) * 2);
            for (uint32_t i = 0; i < frames; ++i) {
                self->scratch_stereo[static_cast<size_t>(i) * 2] = left[i];
                self->scratch_stereo[static_cast<size_t>(i) * 2 + 1] = right[i];
            }
            self->PushStereoFrames(self->scratch_stereo.data(), self->scratch_stereo.size());
        }
        return noErr;
    }

    void StartAsync() {
        auto self = shared_from_this();
        std::thread([self]() { self->InitOnBackgroundThread(); }).detach();
    }

    void InitOnBackgroundThread() {
        @autoreleasepool {
            if (@available(macOS 14.2, *)) {
                if (cancelled.load(std::memory_order_acquire)) return;

                CATapDescription* tapDesc =
                    [[CATapDescription alloc] initStereoGlobalTapButExcludeProcesses:@[]];
                if (tapDesc == nil) {
                    SetError("failed to create CATapDescription");
                    return;
                }
                tapDesc.name = @"WE Layerd Host Audio Tap";
                tapDesc.muteBehavior = CATapUnmuted;
                tapDesc.privateTap = YES;

                AudioObjectID createdTap = kAudioObjectUnknown;
                OSStatus status = AudioHardwareCreateProcessTap(tapDesc, &createdTap);
                if (status != noErr || createdTap == kAudioObjectUnknown) {
                    SetError("AudioHardwareCreateProcessTap failed (OSStatus=" +
                             std::to_string(static_cast<int>(status)) +
                             "); grant System Audio Recording permission");
                    return;
                }
                if (cancelled.load(std::memory_order_acquire)) {
                    AudioHardwareDestroyProcessTap(createdTap);
                    return;
                }
                {
                    std::lock_guard<std::mutex> lock(state_mutex);
                    tap_id = createdTap;
                }

                CFStringRef tapUIDRef = nullptr;
                UInt32 propSize = sizeof(tapUIDRef);
                AudioObjectPropertyAddress uidAddr {
                    kAudioTapPropertyUID,
                    kAudioObjectPropertyScopeGlobal,
                    kAudioObjectPropertyElementMain,
                };
                status = AudioObjectGetPropertyData(
                    createdTap, &uidAddr, 0, nullptr, &propSize, &tapUIDRef);
                if (status != noErr || tapUIDRef == nullptr) {
                    CleanupHandles();
                    SetError("failed to read kAudioTapPropertyUID (OSStatus=" +
                             std::to_string(static_cast<int>(status)) + ")");
                    return;
                }
                NSString* tapUID = CFBridgingRelease(tapUIDRef);

                AudioStreamBasicDescription tapFormat {};
                propSize = sizeof(tapFormat);
                AudioObjectPropertyAddress fmtAddr {
                    kAudioTapPropertyFormat,
                    kAudioObjectPropertyScopeGlobal,
                    kAudioObjectPropertyElementMain,
                };
                if (AudioObjectGetPropertyData(
                        createdTap, &fmtAddr, 0, nullptr, &propSize, &tapFormat) == noErr &&
                    tapFormat.mSampleRate > 0.0) {
                    sample_rate.store(
                        static_cast<uint32_t>(std::lround(tapFormat.mSampleRate)),
                        std::memory_order_release);
                    channels = tapFormat.mChannelsPerFrame > 0 ? tapFormat.mChannelsPerFrame : 2;
                    is_non_interleaved =
                        (tapFormat.mFormatFlags & kAudioFormatFlagIsNonInterleaved) != 0;
                }

                NSString* aggUID = [NSString stringWithFormat:@"com.we-layerd.host-tap.%@",
                                                              [[NSUUID UUID] UUIDString]];
                NSDictionary* subTapDict = @{
                    @kAudioSubTapUIDKey : tapUID,
                    @kAudioSubTapDriftCompensationKey : @YES,
                };
                NSDictionary* aggDesc = @{
                    @kAudioAggregateDeviceNameKey : @"WE Layerd Host Audio Tap",
                    @kAudioAggregateDeviceUIDKey : aggUID,
                    @kAudioAggregateDeviceIsPrivateKey : @YES,
                    @kAudioAggregateDeviceIsStackedKey : @NO,
                    @kAudioAggregateDeviceTapAutoStartKey : @YES,
                    @kAudioAggregateDeviceTapListKey : @[ subTapDict ],
                };

                AudioObjectID createdAgg = kAudioObjectUnknown;
                status = AudioHardwareCreateAggregateDevice(
                    (__bridge CFDictionaryRef)aggDesc, &createdAgg);
                if (status != noErr || createdAgg == kAudioObjectUnknown) {
                    CleanupHandles();
                    SetError("AudioHardwareCreateAggregateDevice failed (OSStatus=" +
                             std::to_string(static_cast<int>(status)) + ")");
                    return;
                }
                if (cancelled.load(std::memory_order_acquire)) {
                    AudioHardwareDestroyAggregateDevice(createdAgg);
                    CleanupHandles();
                    return;
                }
                {
                    std::lock_guard<std::mutex> lock(state_mutex);
                    aggregate_device_id = createdAgg;
                }

                AudioDeviceIOProcID createdProc = nullptr;
                status = AudioDeviceCreateIOProcID(createdAgg, IoProc, this, &createdProc);
                if (status != noErr || createdProc == nullptr) {
                    CleanupHandles();
                    SetError("AudioDeviceCreateIOProcID failed (OSStatus=" +
                             std::to_string(static_cast<int>(status)) + ")");
                    return;
                }
                if (cancelled.load(std::memory_order_acquire)) {
                    AudioDeviceDestroyIOProcID(createdAgg, createdProc);
                    CleanupHandles();
                    return;
                }
                {
                    std::lock_guard<std::mutex> lock(state_mutex);
                    io_proc_id = createdProc;
                }

                running.store(true, std::memory_order_release);
                status = AudioDeviceStart(createdAgg, createdProc);
                if (status != noErr) {
                    running.store(false, std::memory_order_release);
                    CleanupHandles();
                    SetError("AudioDeviceStart failed (OSStatus=" +
                             std::to_string(static_cast<int>(status)) + ")");
                    return;
                }
                if (cancelled.load(std::memory_order_acquire)) {
                    CleanupHandles();
                    return;
                }

                state.store(1, std::memory_order_release);
            } else {
                SetError("CoreAudio Process Tap requires macOS 14.2+");
            }
        }
    }

    void CleanupHandles() {
        running.store(false, std::memory_order_release);
        AudioObjectID agg = kAudioObjectUnknown;
        AudioDeviceIOProcID proc = nullptr;
        AudioObjectID tap = kAudioObjectUnknown;
        {
            std::lock_guard<std::mutex> lock(state_mutex);
            agg = aggregate_device_id;
            proc = io_proc_id;
            tap = tap_id;
            aggregate_device_id = kAudioObjectUnknown;
            io_proc_id = nullptr;
            tap_id = kAudioObjectUnknown;
        }
        if (agg != kAudioObjectUnknown && proc != nullptr) {
            AudioDeviceStop(agg, proc);
            AudioDeviceDestroyIOProcID(agg, proc);
        }
        if (agg != kAudioObjectUnknown) {
            AudioHardwareDestroyAggregateDevice(agg);
        }
        if (tap != kAudioObjectUnknown) {
            if (@available(macOS 14.2, *)) {
                AudioHardwareDestroyProcessTap(tap);
            }
        }
    }

    void Stop() {
        cancelled.store(true, std::memory_order_release);
        CleanupHandles();
    }

    ~MacosAudioTapImpl() { CleanupHandles(); }
};

} // namespace

struct WeMacosAudioTap {
    std::shared_ptr<MacosAudioTapImpl> impl;
};

extern "C" {

WeMacosAudioTap* we_macos_audio_tap_create(void) {
    auto* handle = new WeMacosAudioTap { std::make_shared<MacosAudioTapImpl>() };
    handle->impl->StartAsync();
    return handle;
}

int32_t we_macos_audio_tap_poll_state(WeMacosAudioTap* tap,
                                      uint32_t* out_sample_rate,
                                      char* err_buf,
                                      size_t err_buf_len) {
    if (tap == nullptr || !tap->impl) return -1;
    int32_t st = tap->impl->state.load(std::memory_order_acquire);
    if (out_sample_rate != nullptr) {
        *out_sample_rate = tap->impl->sample_rate.load(std::memory_order_acquire);
    }
    if (st < 0 && err_buf != nullptr && err_buf_len > 0) {
        std::lock_guard<std::mutex> lock(tap->impl->err_mutex);
        std::snprintf(err_buf, err_buf_len, "%s", tap->impl->error_message.c_str());
    }
    return st;
}

size_t we_macos_audio_tap_drain_pcm(WeMacosAudioTap* tap,
                                    float* out_interleaved_stereo,
                                    size_t max_floats,
                                    uint32_t* out_sample_rate) {
    if (tap == nullptr || !tap->impl || out_interleaved_stereo == nullptr || max_floats < 2) {
        return 0;
    }
    if (out_sample_rate != nullptr) {
        *out_sample_rate = tap->impl->sample_rate.load(std::memory_order_acquire);
    }
    size_t cap = max_floats & ~size_t(1);
    std::lock_guard<std::mutex> lock(tap->impl->pcm_mutex);
    size_t avail = tap->impl->pcm_ring.size() & ~size_t(1);
    size_t count = std::min(cap, avail);
    for (size_t i = 0; i < count; ++i) {
        out_interleaved_stereo[i] = tap->impl->pcm_ring.front();
        tap->impl->pcm_ring.pop_front();
    }
    return count;
}

void we_macos_audio_tap_destroy(WeMacosAudioTap* tap) {
    if (tap == nullptr) return;
    if (tap->impl) {
        tap->impl->Stop();
    }
    delete tap;
}

} // extern "C"
