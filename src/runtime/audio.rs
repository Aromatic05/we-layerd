use std::sync::{Arc, OnceLock};
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
use std::{
    thread,
    time::{Duration, Instant},
};

#[cfg(target_os = "linux")]
use anyhow::{Context, Result};
#[cfg(not(target_os = "linux"))]
use anyhow::Result;
#[cfg(target_os = "linux")]
use libpulse_binding::{
    context::{Context as PulseContext, FlagSet as ContextFlagSet, State as ContextState},
    def::BufferAttr,
    mainloop::standard::{IterateResult, Mainloop},
    sample::{Format, Spec},
    stream::{FlagSet as StreamFlagSet, PeekResult, State as StreamState, Stream},
};

pub(crate) const AUDIO_SPECTRUM_BINS: usize = 64;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StereoSpectrum {
    pub(crate) left: [f32; AUDIO_SPECTRUM_BINS],
    pub(crate) right: [f32; AUDIO_SPECTRUM_BINS],
}

impl StereoSpectrum {
    pub(crate) fn flattened(&self) -> Arc<[f32]> {
        let mut values = Vec::with_capacity(AUDIO_SPECTRUM_BINS * 2);
        values.extend_from_slice(&self.left);
        values.extend_from_slice(&self.right);
        values.into()
    }
}

const MAX_SPECTRUM_WINDOW_FRAMES: usize = 4096;

fn cached_full_hann_window() -> &'static ([f32; MAX_SPECTRUM_WINDOW_FRAMES], f32) {
    static WINDOW: OnceLock<([f32; MAX_SPECTRUM_WINDOW_FRAMES], f32)> = OnceLock::new();
    WINDOW.get_or_init(|| {
        let mut weights = [0.0_f32; MAX_SPECTRUM_WINDOW_FRAMES];
        let mut sum = 0.0_f32;
        let denom = (MAX_SPECTRUM_WINDOW_FRAMES - 1) as f32;
        for (index, slot) in weights.iter_mut().enumerate() {
            let phase = std::f32::consts::TAU * index as f32 / denom;
            let value = 0.5 - 0.5 * phase.cos();
            *slot = value;
            sum += value;
        }
        (weights, sum)
    })
}

fn cached_goertzel_coefficients() -> &'static [f32; AUDIO_SPECTRUM_BINS] {
    static COEFFS: OnceLock<[f32; AUDIO_SPECTRUM_BINS]> = OnceLock::new();
    COEFFS.get_or_init(|| {
        let mut coeffs = [0.0_f32; AUDIO_SPECTRUM_BINS];
        for (bin, slot) in coeffs.iter_mut().enumerate() {
            // omega = 2*pi * (nyquist * bin / N_BINS) / sample_rate = pi * bin / N_BINS
            let omega = std::f32::consts::PI * bin as f32 / AUDIO_SPECTRUM_BINS as f32;
            *slot = 2.0 * omega.cos();
        }
        coeffs
    })
}

pub(crate) fn spectrum_from_interleaved_pcm(samples: &[f32], sample_rate: u32) -> StereoSpectrum {
    let mut left = [0.0; AUDIO_SPECTRUM_BINS];
    let mut right = [0.0; AUDIO_SPECTRUM_BINS];
    if sample_rate == 0 || samples.len() < 4 {
        return StereoSpectrum { left, right };
    }

    let frame_count = (samples.len() / 2).min(MAX_SPECTRUM_WINDOW_FRAMES);
    if frame_count < 2 {
        return StereoSpectrum { left, right };
    }
    let start_frame = samples.len() / 2 - frame_count;
    let mut dynamic_window = Vec::new();
    let (window, window_sum): (&[f32], f32) = if frame_count == MAX_SPECTRUM_WINDOW_FRAMES {
        let (weights, sum) = cached_full_hann_window();
        (weights.as_slice(), *sum)
    } else {
        dynamic_window.reserve(frame_count);
        let mut sum = 0.0_f32;
        let denom = (frame_count - 1) as f32;
        for index in 0..frame_count {
            let phase = std::f32::consts::TAU * index as f32 / denom;
            let value = 0.5 - 0.5 * phase.cos();
            dynamic_window.push(value);
            sum += value;
        }
        (dynamic_window.as_slice(), sum)
    };
    if window_sum <= f32::EPSILON {
        return StereoSpectrum { left, right };
    }

    let normalize = 2.0 / window_sum;
    let coeffs = cached_goertzel_coefficients();
    for (exported_bin, &coefficient) in coeffs.iter().enumerate() {
        let mut left_prev = 0.0_f32;
        let mut left_prev2 = 0.0_f32;
        let mut right_prev = 0.0_f32;
        let mut right_prev2 = 0.0_f32;

        for (offset, &weight) in window.iter().enumerate() {
            let frame = start_frame + offset;
            let left_sample = samples[frame * 2] * weight;
            let right_sample = samples[frame * 2 + 1] * weight;
            let left_current = left_sample + coefficient * left_prev - left_prev2;
            left_prev2 = left_prev;
            left_prev = left_current;
            let right_current = right_sample + coefficient * right_prev - right_prev2;
            right_prev2 = right_prev;
            right_prev = right_current;
        }

        let left_power =
            left_prev2 * left_prev2 + left_prev * left_prev - coefficient * left_prev * left_prev2;
        let right_power = right_prev2 * right_prev2 + right_prev * right_prev
            - coefficient * right_prev * right_prev2;
        left[exported_bin] = (left_power.max(0.0).sqrt() * normalize).clamp(0.0, 1.0);
        right[exported_bin] = (right_power.max(0.0).sqrt() * normalize).clamp(0.0, 1.0);
    }

    StereoSpectrum { left, right }
}

#[cfg(any(target_os = "linux", test))]
fn append_recent_pcm_bytes(retained: &mut Vec<f32>, bytes: &[u8], max_samples: usize) {
    if max_samples == 0 {
        retained.clear();
        return;
    }

    let chunks = bytes.chunks_exact(std::mem::size_of::<f32>());
    let incoming_samples = chunks.len();
    if incoming_samples >= max_samples {
        retained.clear();
        retained.extend(
            chunks
                .skip(incoming_samples - max_samples)
                .map(|bytes| f32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
        );
        return;
    }

    let overflow = retained.len().saturating_add(incoming_samples).saturating_sub(max_samples);
    if overflow > 0 {
        retained.drain(..overflow.min(retained.len()));
    }
    retained
        .extend(chunks.map(|bytes| f32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])));
}

fn append_recent_silence(retained: &mut Vec<f32>, incoming_samples: usize, max_samples: usize) {
    if max_samples == 0 {
        retained.clear();
        return;
    }
    if incoming_samples >= max_samples {
        retained.clear();
        retained.resize(max_samples, 0.0);
        return;
    }

    let overflow = retained.len().saturating_add(incoming_samples).saturating_sub(max_samples);
    if overflow > 0 {
        retained.drain(..overflow.min(retained.len()));
    }
    retained.resize(retained.len() + incoming_samples, 0.0);
}

#[cfg(target_os = "linux")]
pub(crate) struct PulseAudioCapture {
    // Keep the dependency objects in destruction order: stream -> context -> mainloop.
    stream: Stream,
    context: PulseContext,
    mainloop: Mainloop,
    sample_rate: u32,
    frame_count: usize,
    samples: Vec<f32>,
}

#[cfg(target_os = "linux")]
impl PulseAudioCapture {
    pub(crate) fn connect(
        source: &str,
        sample_rate: u32,
        update_hz: u32,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Option<Self>> {
        if cancelled() {
            return Ok(None);
        }
        let sample_rate = sample_rate.clamp(8_000, 192_000);
        let update_hz = update_hz.clamp(5, 60);
        let spec = Spec { format: Format::FLOAT32NE, channels: 2, rate: sample_rate };
        if !spec.is_valid() {
            anyhow::bail!("invalid PulseAudio sample specification");
        }
        let frame_count = (sample_rate / update_hz).clamp(128, 4096) as usize;
        let fragment_bytes = frame_count
            .checked_mul(2)
            .and_then(|samples| samples.checked_mul(std::mem::size_of::<f32>()))
            .and_then(|bytes| u32::try_from(bytes).ok())
            .context("PulseAudio fragment size overflow")?;

        let mut mainloop = Mainloop::new().context("failed to create PulseAudio mainloop")?;
        let mut context = PulseContext::new(&mainloop, "we-layerd")
            .context("failed to create PulseAudio context")?;
        context
            .connect(None, ContextFlagSet::NOFLAGS, None)
            .context("failed to start PulseAudio context connection")?;
        if !drive_pulse_until(&mut mainloop, Duration::from_secs(2), &mut cancelled, || {
            match context.get_state() {
                ContextState::Ready => Ok(true),
                ContextState::Failed | ContextState::Terminated => {
                    Err(anyhow::anyhow!("PulseAudio context failed: {}", context.errno()))
                }
                _ => Ok(false),
            }
        })? {
            return Ok(None);
        }

        let mut stream = Stream::new(&mut context, "Wallpaper audio spectrum", &spec, None)
            .context("failed to create PulseAudio record stream")?;
        let buffer_attr = BufferAttr {
            maxlength: fragment_bytes.saturating_mul(4),
            tlength: u32::MAX,
            prebuf: u32::MAX,
            minreq: u32::MAX,
            fragsize: fragment_bytes,
        };
        stream
            .connect_record(Some(source), Some(&buffer_attr), StreamFlagSet::ADJUST_LATENCY)
            .context("failed to connect PulseAudio monitor source")?;
        if !drive_pulse_until(
            &mut mainloop,
            Duration::from_secs(2),
            &mut cancelled,
            || match stream.get_state() {
                StreamState::Ready => Ok(true),
                StreamState::Failed | StreamState::Terminated => {
                    Err(anyhow::anyhow!("PulseAudio record stream failed"))
                }
                _ => Ok(false),
            },
        )? {
            return Ok(None);
        }

        Ok(Some(Self {
            stream,
            context,
            mainloop,
            sample_rate,
            frame_count,
            samples: Vec::with_capacity(frame_count * 2),
        }))
    }

    pub(crate) fn poll_spectrum(&mut self) -> Result<Option<Arc<[f32]>>> {
        match self.mainloop.iterate(false) {
            IterateResult::Success(_) => {}
            IterateResult::Quit(_) => anyhow::bail!("PulseAudio mainloop quit"),
            IterateResult::Err(error) => anyhow::bail!("PulseAudio mainloop failed: {error}"),
        }
        match self.context.get_state() {
            ContextState::Failed | ContextState::Terminated => {
                anyhow::bail!("PulseAudio context disconnected: {}", self.context.errno())
            }
            _ => {}
        }
        match self.stream.get_state() {
            StreamState::Failed | StreamState::Terminated => {
                anyhow::bail!("PulseAudio record stream disconnected")
            }
            _ => {}
        }

        let required_samples = self.frame_count * 2;
        loop {
            match self.stream.peek().context("failed to peek PulseAudio samples")? {
                PeekResult::Empty => break,
                PeekResult::Hole(bytes) => append_recent_silence(
                    &mut self.samples,
                    bytes / std::mem::size_of::<f32>(),
                    required_samples,
                ),
                PeekResult::Data(bytes) => {
                    append_recent_pcm_bytes(&mut self.samples, bytes, required_samples)
                }
            }
            self.stream.discard().context("failed to consume PulseAudio samples")?;
        }

        if self.samples.len() < required_samples {
            return Ok(None);
        }
        debug_assert_eq!(self.samples.len(), required_samples);
        let spectrum = spectrum_from_interleaved_pcm(&self.samples, self.sample_rate).flattened();
        self.samples.clear();
        Ok(Some(spectrum))
    }
}

#[cfg(target_os = "linux")]
impl Drop for PulseAudioCapture {
    fn drop(&mut self) {
        let _ = self.stream.disconnect();
        self.context.disconnect();
    }
}

#[cfg(target_os = "linux")]
fn drive_pulse_until(
    mainloop: &mut Mainloop,
    timeout: Duration,
    cancelled: &mut impl FnMut() -> bool,
    mut ready: impl FnMut() -> Result<bool>,
) -> Result<bool> {
    let deadline = Instant::now() + timeout;
    loop {
        if cancelled() {
            return Ok(false);
        }
        match mainloop.iterate(false) {
            IterateResult::Success(_) => {}
            IterateResult::Quit(_) => anyhow::bail!("PulseAudio mainloop quit during setup"),
            IterateResult::Err(error) => {
                anyhow::bail!("PulseAudio mainloop failed during setup: {error}")
            }
        }
        if ready()? {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            anyhow::bail!("timed out while connecting PulseAudio capture");
        }
        thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(target_os = "macos")]
mod macos_tap {
    use std::ffi::{c_char, c_void, CStr};

    extern "C" {
        pub(super) fn we_macos_audio_tap_create() -> *mut c_void;
        pub(super) fn we_macos_audio_tap_poll_state(
            tap: *mut c_void,
            out_sample_rate: *mut u32,
            err_buf: *mut c_char,
            err_buf_len: usize,
        ) -> i32;
        pub(super) fn we_macos_audio_tap_drain_pcm(
            tap: *mut c_void,
            out_interleaved_stereo: *mut f32,
            max_floats: usize,
            out_sample_rate: *mut u32,
        ) -> usize;
        pub(super) fn we_macos_audio_tap_destroy(tap: *mut c_void);
    }

    pub(super) fn err_buf_to_string(buf: &[c_char]) -> String {
        unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().into_owned()
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn append_recent_pcm_floats(retained: &mut Vec<f32>, incoming: &[f32], max_samples: usize) {
    if max_samples == 0 {
        retained.clear();
        return;
    }
    if incoming.len() >= max_samples {
        retained.clear();
        retained.extend_from_slice(&incoming[incoming.len() - max_samples..]);
        return;
    }
    let overflow = retained.len().saturating_add(incoming.len()).saturating_sub(max_samples);
    if overflow > 0 {
        retained.drain(..overflow.min(retained.len()));
    }
    retained.extend_from_slice(incoming);
}

#[cfg(target_os = "macos")]
pub(crate) struct PulseAudioCapture {
    tap: *mut std::ffi::c_void,
    sample_rate: u32,
    window_samples: usize,
    update_interval: Duration,
    last_emit: Instant,
    samples: Vec<f32>,
    drain_buf: Vec<f32>,
}

#[cfg(target_os = "macos")]
unsafe impl Send for PulseAudioCapture {}

#[cfg(target_os = "macos")]
impl PulseAudioCapture {
    pub(crate) fn connect(
        _source: &str,
        sample_rate: u32,
        update_hz: u32,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Option<Self>> {
        let tap = unsafe { macos_tap::we_macos_audio_tap_create() };
        if tap.is_null() {
            anyhow::bail!("failed to allocate macOS CoreAudio Process Tap");
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut detected_sr = sample_rate.max(8_000);
        let mut err_buf = [0 as std::ffi::c_char; 512];
        loop {
            if cancelled() {
                unsafe { macos_tap::we_macos_audio_tap_destroy(tap) };
                return Ok(None);
            }
            let st = unsafe {
                macos_tap::we_macos_audio_tap_poll_state(
                    tap,
                    &mut detected_sr,
                    err_buf.as_mut_ptr(),
                    err_buf.len(),
                )
            };
            if st > 0 {
                break;
            }
            if st < 0 {
                unsafe { macos_tap::we_macos_audio_tap_destroy(tap) };
                let msg = macos_tap::err_buf_to_string(&err_buf);
                anyhow::bail!("macOS CoreAudio Process Tap failed: {msg}");
            }
            if Instant::now() >= deadline {
                unsafe { macos_tap::we_macos_audio_tap_destroy(tap) };
                anyhow::bail!(
                    "timed out waiting for macOS CoreAudio Process Tap (check System Audio Recording permission)"
                );
            }
            thread::sleep(Duration::from_millis(10));
        }

        let sr = if detected_sr >= 8_000 { detected_sr } else { 48_000 };
        let hz = update_hz.clamp(1, 120);
        let update_interval = Duration::from_secs_f64(1.0 / hz as f64);
        let window_samples = 4096 * 2;
        Ok(Some(Self {
            tap,
            sample_rate: sr,
            window_samples,
            update_interval,
            last_emit: Instant::now() - update_interval,
            samples: vec![0.0; window_samples],
            drain_buf: vec![0.0; 16_384],
        }))
    }

    pub(crate) fn poll_spectrum(&mut self) -> Result<Option<Arc<[f32]>>> {
        let mut sr = self.sample_rate;
        let n = unsafe {
            macos_tap::we_macos_audio_tap_drain_pcm(
                self.tap,
                self.drain_buf.as_mut_ptr(),
                self.drain_buf.len(),
                &mut sr,
            )
        };
        if sr >= 8_000 {
            self.sample_rate = sr;
        }
        if n >= 2 {
            append_recent_pcm_floats(&mut self.samples, &self.drain_buf[..n], self.window_samples);
        }

        let now = Instant::now();
        if now.duration_since(self.last_emit) < self.update_interval {
            return Ok(None);
        }
        if n == 0 {
            let silence_frames = ((self.sample_rate as f64) * self.update_interval.as_secs_f64())
                .round() as usize;
            append_recent_silence(
                &mut self.samples,
                silence_frames.saturating_mul(2),
                self.window_samples,
            );
        }
        self.last_emit = now;
        let spectrum = spectrum_from_interleaved_pcm(&self.samples, self.sample_rate);
        Ok(Some(spectrum.flattened()))
    }
}

#[cfg(target_os = "macos")]
impl Drop for PulseAudioCapture {
    fn drop(&mut self) {
        if !self.tap.is_null() {
            unsafe { macos_tap::we_macos_audio_tap_destroy(self.tap) };
            self.tap = std::ptr::null_mut();
        }
    }
}

#[cfg(target_os = "windows")]
mod wasapi {
    use std::ffi::c_void;
    use windows_sys::core::GUID;
    use windows_sys::Win32::Media::Audio::{
        AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
        WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVE_FORMAT_PCM,
    };
    use windows_sys::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_MULTITHREADED,
    };

    pub(super) const WAVE_FORMAT_IEEE_FLOAT: u16 = 0x0003;
    pub(super) const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
    const RPC_E_CHANGED_MODE: i32 = 0x80010106u32 as i32;
    const AUDCLNT_S_BUFFER_EMPTY: i32 = 0x08890001;
    const AUDCLNT_E_DEVICE_INVALIDATED: i32 = 0x88890004u32 as i32;

    const CLSID_MM_DEVICE_ENUMERATOR: GUID = GUID {
        data1: 0xBCDE0395,
        data2: 0xE52F,
        data3: 0x467C,
        data4: [0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E],
    };
    const IID_IMM_DEVICE_ENUMERATOR: GUID = GUID {
        data1: 0xA95664D2,
        data2: 0x9614,
        data3: 0x4F35,
        data4: [0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6],
    };
    const IID_IAUDIO_CLIENT: GUID = GUID {
        data1: 0x1CB9AD4C,
        data2: 0xDBFA,
        data3: 0x4C32,
        data4: [0xB1, 0x78, 0xC2, 0xF5, 0x68, 0xA7, 0x03, 0xB2],
    };
    const IID_IAUDIO_CAPTURE_CLIENT: GUID = GUID {
        data1: 0xC8ADBD64,
        data2: 0xE71E,
        data3: 0x48A0,
        data4: [0xA4, 0xDE, 0x18, 0x5C, 0x39, 0x5C, 0xD3, 0x17],
    };
    const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID = GUID {
        data1: 0x00000003,
        data2: 0x0000,
        data3: 0x0010,
        data4: [0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71],
    };
    const KSDATAFORMAT_SUBTYPE_PCM: GUID = GUID {
        data1: 0x00000001,
        data2: 0x0000,
        data3: 0x0010,
        data4: [0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71],
    };

    fn guid_eq(a: &GUID, b: &GUID) -> bool {
        a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
    }

    unsafe fn com_release(ptr: *mut c_void) {
        if !ptr.is_null() {
            let vtbl = *(ptr as *const *const usize);
            let release: unsafe extern "system" fn(*mut c_void) -> u32 =
                std::mem::transmute(*vtbl.add(2));
            release(ptr);
        }
    }

    pub(super) struct WasapiLoopback {
        com_owned: bool,
        audio_client: *mut c_void,
        capture_client: *mut c_void,
        pub(super) sample_rate: u32,
        pub(super) channels: usize,
        pub(super) is_float: bool,
        pub(super) bits_per_sample: u16,
    }

    unsafe impl Send for WasapiLoopback {}

    impl WasapiLoopback {
        pub(super) fn open() -> anyhow::Result<Self> {
            unsafe {
                let hr = CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32);
                let com_owned = if hr >= 0 {
                    true
                } else if hr == RPC_E_CHANGED_MODE {
                    false
                } else {
                    anyhow::bail!("CoInitializeEx failed: 0x{:08x}", hr as u32);
                };

                let mut enumerator: *mut c_void = std::ptr::null_mut();
                let hr = CoCreateInstance(
                    &CLSID_MM_DEVICE_ENUMERATOR,
                    std::ptr::null_mut(),
                    CLSCTX_ALL,
                    &IID_IMM_DEVICE_ENUMERATOR,
                    &mut enumerator,
                );
                if hr < 0 || enumerator.is_null() {
                    if com_owned {
                        CoUninitialize();
                    }
                    anyhow::bail!("CoCreateInstance(MMDeviceEnumerator) failed: 0x{:08x}", hr as u32);
                }

                let enum_vtbl = *(enumerator as *const *const usize);
                let get_default_endpoint: unsafe extern "system" fn(
                    *mut c_void,
                    i32,
                    i32,
                    *mut *mut c_void,
                ) -> i32 = std::mem::transmute(*enum_vtbl.add(4));
                let mut device: *mut c_void = std::ptr::null_mut();
                let hr = get_default_endpoint(enumerator, 0 /* eRender */, 0 /* eConsole */, &mut device);
                com_release(enumerator);
                if hr < 0 || device.is_null() {
                    if com_owned {
                        CoUninitialize();
                    }
                    anyhow::bail!("GetDefaultAudioEndpoint failed: 0x{:08x}", hr as u32);
                }

                let dev_vtbl = *(device as *const *const usize);
                let activate: unsafe extern "system" fn(
                    *mut c_void,
                    *const GUID,
                    u32,
                    *mut c_void,
                    *mut *mut c_void,
                ) -> i32 = std::mem::transmute(*dev_vtbl.add(3));
                let mut audio_client: *mut c_void = std::ptr::null_mut();
                let hr = activate(
                    device,
                    &IID_IAUDIO_CLIENT,
                    CLSCTX_ALL,
                    std::ptr::null_mut(),
                    &mut audio_client,
                );
                com_release(device);
                if hr < 0 || audio_client.is_null() {
                    if com_owned {
                        CoUninitialize();
                    }
                    anyhow::bail!("IMMDevice::Activate(IAudioClient) failed: 0x{:08x}", hr as u32);
                }

                let client_vtbl = *(audio_client as *const *const usize);
                let get_mix_format: unsafe extern "system" fn(
                    *mut c_void,
                    *mut *mut WAVEFORMATEX,
                ) -> i32 = std::mem::transmute(*client_vtbl.add(8));
                let mut mix_fmt: *mut WAVEFORMATEX = std::ptr::null_mut();
                let hr = get_mix_format(audio_client, &mut mix_fmt);
                if hr < 0 || mix_fmt.is_null() {
                    com_release(audio_client);
                    if com_owned {
                        CoUninitialize();
                    }
                    anyhow::bail!("IAudioClient::GetMixFormat failed: 0x{:08x}", hr as u32);
                }

                let fmt_tag = std::ptr::addr_of!((*mix_fmt).wFormatTag).read_unaligned();
                let channels = std::ptr::addr_of!((*mix_fmt).nChannels).read_unaligned() as usize;
                let sample_rate = std::ptr::addr_of!((*mix_fmt).nSamplesPerSec).read_unaligned();
                let bits_per_sample =
                    std::ptr::addr_of!((*mix_fmt).wBitsPerSample).read_unaligned();
                let is_float = if fmt_tag == WAVE_FORMAT_IEEE_FLOAT {
                    true
                } else if fmt_tag == WAVE_FORMAT_PCM as u16 {
                    false
                } else if fmt_tag == WAVE_FORMAT_EXTENSIBLE {
                    let ext = mix_fmt as *const WAVEFORMATEXTENSIBLE;
                    let sub = std::ptr::addr_of!((*ext).SubFormat).read_unaligned();
                    if guid_eq(&sub, &KSDATAFORMAT_SUBTYPE_IEEE_FLOAT) {
                        true
                    } else if guid_eq(&sub, &KSDATAFORMAT_SUBTYPE_PCM) {
                        false
                    } else {
                        CoTaskMemFree(mix_fmt.cast());
                        com_release(audio_client);
                        if com_owned {
                            CoUninitialize();
                        }
                        anyhow::bail!("unsupported WASAPI mix SubFormat");
                    }
                } else {
                    CoTaskMemFree(mix_fmt.cast());
                    com_release(audio_client);
                    if com_owned {
                        CoUninitialize();
                    }
                    anyhow::bail!("unsupported WASAPI mix format tag {fmt_tag}");
                };

                // 200ms shared loopback buffer (in 100ns units)
                let initialize: unsafe extern "system" fn(
                    *mut c_void,
                    i32,
                    u32,
                    i64,
                    i64,
                    *const WAVEFORMATEX,
                    *const GUID,
                ) -> i32 = std::mem::transmute(*client_vtbl.add(3));
                let hr = initialize(
                    audio_client,
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_LOOPBACK,
                    2_000_000,
                    0,
                    mix_fmt,
                    std::ptr::null(),
                );
                CoTaskMemFree(mix_fmt.cast());
                if hr < 0 {
                    com_release(audio_client);
                    if com_owned {
                        CoUninitialize();
                    }
                    anyhow::bail!("IAudioClient::Initialize(LOOPBACK) failed: 0x{:08x}", hr as u32);
                }

                let get_service: unsafe extern "system" fn(
                    *mut c_void,
                    *const GUID,
                    *mut *mut c_void,
                ) -> i32 = std::mem::transmute(*client_vtbl.add(14));
                let mut capture_client: *mut c_void = std::ptr::null_mut();
                let hr = get_service(audio_client, &IID_IAUDIO_CAPTURE_CLIENT, &mut capture_client);
                if hr < 0 || capture_client.is_null() {
                    com_release(audio_client);
                    if com_owned {
                        CoUninitialize();
                    }
                    anyhow::bail!(
                        "IAudioClient::GetService(IAudioCaptureClient) failed: 0x{:08x}",
                        hr as u32
                    );
                }

                let start: unsafe extern "system" fn(*mut c_void) -> i32 =
                    std::mem::transmute(*client_vtbl.add(10));
                let hr = start(audio_client);
                if hr < 0 {
                    com_release(capture_client);
                    com_release(audio_client);
                    if com_owned {
                        CoUninitialize();
                    }
                    anyhow::bail!("IAudioClient::Start failed: 0x{:08x}", hr as u32);
                }

                Ok(Self {
                    com_owned,
                    audio_client,
                    capture_client,
                    sample_rate: sample_rate.max(8_000),
                    channels: channels.max(1),
                    is_float,
                    bits_per_sample,
                })
            }
        }

        pub(super) fn drain_into(&mut self, out_stereo: &mut Vec<f32>) -> anyhow::Result<usize> {
            out_stereo.clear();
            unsafe {
                let cap_vtbl = *(self.capture_client as *const *const usize);
                let get_next_packet_size: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32 =
                    std::mem::transmute(*cap_vtbl.add(5));
                let get_buffer: unsafe extern "system" fn(
                    *mut c_void,
                    *mut *const u8,
                    *mut u32,
                    *mut u32,
                    *mut u64,
                    *mut u64,
                ) -> i32 = std::mem::transmute(*cap_vtbl.add(3));
                let release_buffer: unsafe extern "system" fn(*mut c_void, u32) -> i32 =
                    std::mem::transmute(*cap_vtbl.add(4));

                let mut total_frames = 0usize;
                loop {
                    let mut packet_frames: u32 = 0;
                    let hr = get_next_packet_size(self.capture_client, &mut packet_frames);
                    if hr == AUDCLNT_E_DEVICE_INVALIDATED {
                        anyhow::bail!("WASAPI audio device invalidated");
                    }
                    if hr < 0 || packet_frames == 0 {
                        break;
                    }

                    let mut data: *const u8 = std::ptr::null();
                    let mut num_frames: u32 = 0;
                    let mut flags: u32 = 0;
                    let hr = get_buffer(
                        self.capture_client,
                        &mut data,
                        &mut num_frames,
                        &mut flags,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                    );
                    if hr == AUDCLNT_S_BUFFER_EMPTY {
                        break;
                    }
                    if hr == AUDCLNT_E_DEVICE_INVALIDATED {
                        anyhow::bail!("WASAPI audio device invalidated");
                    }
                    if hr < 0 {
                        anyhow::bail!("IAudioCaptureClient::GetBuffer failed: 0x{:08x}", hr as u32);
                    }

                    let frames = num_frames as usize;
                    if frames > 0 {
                        if (flags & (AUDCLNT_BUFFERFLAGS_SILENT as u32)) != 0 || data.is_null() {
                            out_stereo.resize(out_stereo.len() + frames * 2, 0.0);
                        } else {
                            let bytes_per_sample = (self.bits_per_sample as usize) / 8;
                            let byte_len = frames * self.channels * bytes_per_sample;
                            let slice = std::slice::from_raw_parts(data, byte_len);
                            super::convert_wasapi_frames_to_stereo_f32(
                                slice,
                                frames,
                                self.channels,
                                self.is_float,
                                self.bits_per_sample,
                                out_stereo,
                            );
                        }
                        total_frames += frames;
                    }
                    let _ = release_buffer(self.capture_client, num_frames);
                    if total_frames >= 16_384 {
                        break;
                    }
                }
                Ok(total_frames)
            }
        }
    }

    impl Drop for WasapiLoopback {
        fn drop(&mut self) {
            unsafe {
                if !self.audio_client.is_null() {
                    let client_vtbl = *(self.audio_client as *const *const usize);
                    let stop: unsafe extern "system" fn(*mut c_void) -> i32 =
                        std::mem::transmute(*client_vtbl.add(11));
                    let _ = stop(self.audio_client);
                }
                com_release(self.capture_client);
                com_release(self.audio_client);
                if self.com_owned {
                    CoUninitialize();
                }
            }
        }
    }
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn convert_wasapi_frames_to_stereo_f32(
    raw: &[u8],
    frames: usize,
    channels: usize,
    is_float: bool,
    bits_per_sample: u16,
    out: &mut Vec<f32>,
) {
    if frames == 0 || channels == 0 {
        return;
    }
    out.reserve(frames * 2);
    if is_float && bits_per_sample == 32 {
        let frame_bytes = channels * 4;
        for frame in raw.chunks_exact(frame_bytes).take(frames) {
            let left = f32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]);
            let right = if channels >= 2 {
                f32::from_le_bytes([frame[4], frame[5], frame[6], frame[7]])
            } else {
                left
            };
            out.push(left);
            out.push(right);
        }
    } else if !is_float && bits_per_sample == 16 {
        let frame_bytes = channels * 2;
        for frame in raw.chunks_exact(frame_bytes).take(frames) {
            let left = i16::from_le_bytes([frame[0], frame[1]]) as f32 / 32768.0;
            let right = if channels >= 2 {
                i16::from_le_bytes([frame[2], frame[3]]) as f32 / 32768.0
            } else {
                left
            };
            out.push(left);
            out.push(right);
        }
    } else {
        out.resize(out.len() + frames * 2, 0.0);
    }
}

#[cfg(target_os = "windows")]
pub(crate) struct PulseAudioCapture {
    loopback: wasapi::WasapiLoopback,
    window_samples: usize,
    update_interval: Duration,
    last_emit: Instant,
    samples: Vec<f32>,
    drain_buf: Vec<f32>,
}

#[cfg(target_os = "windows")]
impl PulseAudioCapture {
    pub(crate) fn connect(
        _source: &str,
        _sample_rate: u32,
        update_hz: u32,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Option<Self>> {
        if cancelled() {
            return Ok(None);
        }
        let loopback = wasapi::WasapiLoopback::open()?;
        let hz = update_hz.clamp(5, 60);
        let update_interval = Duration::from_secs_f64(1.0 / hz as f64);
        let window_samples = 4096 * 2;
        Ok(Some(Self {
            loopback,
            window_samples,
            update_interval,
            last_emit: Instant::now() - update_interval,
            samples: vec![0.0; window_samples],
            drain_buf: Vec::with_capacity(4096 * 2),
        }))
    }

    pub(crate) fn poll_spectrum(&mut self) -> Result<Option<Arc<[f32]>>> {
        let frames = self.loopback.drain_into(&mut self.drain_buf)?;
        if frames > 0 && !self.drain_buf.is_empty() {
            append_recent_pcm_floats(&mut self.samples, &self.drain_buf, self.window_samples);
        }

        let now = Instant::now();
        if now.duration_since(self.last_emit) < self.update_interval {
            thread::sleep(Duration::from_millis(5));
            return Ok(None);
        }
        if frames == 0 {
            let silence_frames = ((self.loopback.sample_rate as f64)
                * self.update_interval.as_secs_f64())
            .round() as usize;
            append_recent_silence(
                &mut self.samples,
                silence_frames.saturating_mul(2),
                self.window_samples,
            );
        }
        self.last_emit = now;
        let spectrum = spectrum_from_interleaved_pcm(&self.samples, self.loopback.sample_rate);
        Ok(Some(spectrum.flattened()))
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub(crate) struct PulseAudioCapture;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
impl PulseAudioCapture {
    pub(crate) fn connect(
        _source: &str,
        _sample_rate: u32,
        _update_hz: u32,
        _cancelled: impl FnMut() -> bool,
    ) -> Result<Option<Self>> {
        anyhow::bail!("PulseAudio loopback capture is only supported on Linux")
    }

    pub(crate) fn poll_spectrum(&mut self) -> Result<Option<Arc<[f32]>>> {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;

    use super::{
        append_recent_pcm_bytes, append_recent_silence, convert_wasapi_frames_to_stereo_f32,
        spectrum_from_interleaved_pcm, AUDIO_SPECTRUM_BINS,
    };

    fn stereo_sine(frequency_hz: f32, sample_rate: u32, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|index| {
                let sample = (TAU * frequency_hz * index as f32 / sample_rate as f32).sin();
                [sample, sample]
            })
            .collect()
    }

    #[test]
    fn silence_produces_zero_spectrum_in_renderer_channel_order() {
        let spectrum = spectrum_from_interleaved_pcm(&vec![0.0; 2048 * 2], 48_000);
        assert!(spectrum.left.iter().all(|value| *value == 0.0));
        assert!(spectrum.right.iter().all(|value| *value == 0.0));

        let flattened = spectrum.flattened();
        assert_eq!(flattened.len(), AUDIO_SPECTRUM_BINS * 2);
        assert_eq!(&flattened[..AUDIO_SPECTRUM_BINS], spectrum.left.as_slice());
        assert_eq!(&flattened[AUDIO_SPECTRUM_BINS..], spectrum.right.as_slice());
    }

    #[test]
    fn sine_energy_is_concentrated_near_its_expected_frequency_bin() {
        let sample_rate = 48_000;
        let spectrum =
            spectrum_from_interleaved_pcm(&stereo_sine(1_500.0, sample_rate, 2048), sample_rate);
        let peak = spectrum
            .left
            .iter()
            .enumerate()
            .max_by(|(_, left), (_, right)| left.total_cmp(right))
            .map(|(index, _)| index)
            .expect("spectrum has bins");

        // The 64 exported bins cover 0..Nyquist linearly, so 1.5 kHz lands near bin 4.
        assert!((3..=5).contains(&peak), "unexpected 1.5 kHz peak bin {peak}");
        assert!(spectrum.left[peak] > 0.5);
        assert!((spectrum.left[peak] - spectrum.right[peak]).abs() < 0.001);
    }

    #[test]
    fn pulse_backlog_retains_only_the_latest_bounded_sample_window() {
        let mut retained = vec![1.0_f32, 2.0];
        let incoming =
            (3_u32..=12).flat_map(|value| (value as f32).to_ne_bytes()).collect::<Vec<_>>();

        append_recent_pcm_bytes(&mut retained, &incoming, 4);
        assert_eq!(retained, vec![9.0, 10.0, 11.0, 12.0]);

        append_recent_silence(&mut retained, 10_000, 4);
        assert_eq!(retained, vec![0.0; 4]);
    }

    #[test]
    fn wasapi_pcm_and_float_conversion_downmixes_to_stereo_f32() {
        // Float32 4-channel frame -> takes front L/R
        let mut raw_f32 = Vec::new();
        for v in [0.25_f32, -0.5_f32, 0.9_f32, -0.9_f32] {
            raw_f32.extend_from_slice(&v.to_le_bytes());
        }
        let mut out = Vec::new();
        convert_wasapi_frames_to_stereo_f32(&raw_f32, 1, 4, true, 32, &mut out);
        assert_eq!(out, vec![0.25, -0.5]);

        // PCM16 mono frame -> duplicates to L/R
        let raw_i16 = 16384_i16.to_le_bytes();
        out.clear();
        convert_wasapi_frames_to_stereo_f32(&raw_i16, 1, 1, false, 16, &mut out);
        assert!((out[0] - 0.5).abs() < 1e-4);
        assert!((out[1] - 0.5).abs() < 1e-4);
    }
}
