//! Native Windows audio I/O (PCM16 mic capture, speaker playback, device listing, WAV encoding)
//! via zero-dependency `winmm.dll` FFI.

/// Gemini Live microphone input sample rate (16 kHz mono PCM16).
pub const GEMINI_INPUT_RATE: u32 = 16_000;

/// Gemini Live speaker output sample rate (24 kHz mono PCM16).
pub const GEMINI_OUTPUT_RATE: u32 = 24_000;

/// Default streaming mic chunk duration in milliseconds (40 ms = 640 samples = 1280 bytes at 16 kHz).
pub const DEFAULT_CHUNK_MS: u32 = 40;

/// Computes exact byte length for one mono PCM16 chunk at `sample_rate` and `chunk_ms`.
pub fn pcm16_chunk_bytes(sample_rate: u32, chunk_ms: u32) -> usize {
    let sr = sample_rate.clamp(8_000, 48_000) as usize;
    let ms = chunk_ms.clamp(10, 500) as usize;
    ((sr * ms) / 1000).max(1) * 2
}

/// One Windows audio capture or playback endpoint reported by `winmm`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDevice {
    pub id: u32,
    pub name: String,
    pub channels: u16,
}

/// Encodes interleaved PCM16 samples into a standard RIFF/WAVE byte buffer.
pub fn encode_wav_pcm16(samples: &[i16], sample_rate: u32, channels: u16) -> Vec<u8> {
    let ch = channels.max(1);
    let sr = sample_rate.max(1);
    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36u32.saturating_add(data_bytes);
    let block_align = ch.saturating_mul(2);
    let byte_rate = sr.saturating_mul(u32::from(block_align));

    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // WAVE_FORMAT_PCM
    out.extend_from_slice(&ch.to_le_bytes());
    out.extend_from_slice(&sr.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

#[cfg(windows)]
mod imp {
    use super::AudioDevice;
    use crate::win32_native::decode_utf16_z;
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr;
    use std::thread;
    use std::time::{Duration, Instant};

    const WAVE_MAPPER: u32 = 0xFFFF_FFFF;
    const WAVE_FORMAT_PCM: u16 = 1;
    const CALLBACK_NULL: u32 = 0;
    const CALLBACK_EVENT: u32 = 0x0005_0000;
    const MMSYSERR_NOERROR: u32 = 0;
    const WHDR_DONE: u32 = 0x0000_0001;

    #[repr(C, packed(1))]
    #[derive(Clone, Copy, Default)]
    struct WaveFormatEx {
        w_format_tag: u16,
        n_channels: u16,
        n_samples_per_sec: u32,
        n_avg_bytes_per_sec: u32,
        n_block_align: u16,
        w_bits_per_sample: u16,
        cb_size: u16,
    }

    #[repr(C, packed(1))]
    #[derive(Clone, Copy)]
    struct WaveHdr {
        lp_data: *mut u8,
        dw_buffer_length: u32,
        dw_bytes_recorded: u32,
        dw_user: usize,
        dw_flags: u32,
        dw_loops: u32,
        lp_next: *mut WaveHdr,
        reserved: usize,
    }

    impl Default for WaveHdr {
        fn default() -> Self {
            Self {
                lp_data: ptr::null_mut(),
                dw_buffer_length: 0,
                dw_bytes_recorded: 0,
                dw_user: 0,
                dw_flags: 0,
                dw_loops: 0,
                lp_next: ptr::null_mut(),
                reserved: 0,
            }
        }
    }

    #[repr(C, packed(1))]
    #[derive(Clone, Copy)]
    struct WaveInCapsW {
        w_mid: u16,
        w_pid: u16,
        v_driver_version: u32,
        sz_pname: [u16; 32],
        dw_formats: u32,
        w_channels: u16,
        w_reserved1: u16,
    }

    impl Default for WaveInCapsW {
        fn default() -> Self {
            // SAFETY: Plain old data struct; all-zero is a valid initial state.
            unsafe { std::mem::zeroed() }
        }
    }

    #[repr(C, packed(1))]
    #[derive(Clone, Copy)]
    struct WaveOutCapsW {
        w_mid: u16,
        w_pid: u16,
        v_driver_version: u32,
        sz_pname: [u16; 32],
        dw_formats: u32,
        w_channels: u16,
        w_reserved1: u16,
        dw_support: u32,
    }

    impl Default for WaveOutCapsW {
        fn default() -> Self {
            // SAFETY: Plain old data struct; all-zero is a valid initial state.
            unsafe { std::mem::zeroed() }
        }
    }

    #[link(name = "winmm")]
    unsafe extern "system" {
        fn waveInGetNumDevs() -> u32;
        fn waveInGetDevCapsW(u_device_id: usize, pwic: *mut WaveInCapsW, cbwic: u32) -> u32;
        fn waveInOpen(
            phwi: *mut *mut c_void,
            u_device_id: u32,
            pwfx: *const WaveFormatEx,
            dw_callback: usize,
            dw_instance: usize,
            fdw_open: u32,
        ) -> u32;
        fn waveInPrepareHeader(hwi: *mut c_void, pwh: *mut WaveHdr, cbwh: u32) -> u32;
        fn waveInUnprepareHeader(hwi: *mut c_void, pwh: *mut WaveHdr, cbwh: u32) -> u32;
        fn waveInAddBuffer(hwi: *mut c_void, pwh: *mut WaveHdr, cbwh: u32) -> u32;
        fn waveInStart(hwi: *mut c_void) -> u32;
        fn waveInStop(hwi: *mut c_void) -> u32;
        fn waveInReset(hwi: *mut c_void) -> u32;
        fn waveInClose(hwi: *mut c_void) -> u32;

        fn waveOutGetNumDevs() -> u32;
        fn waveOutGetDevCapsW(u_device_id: usize, pwoc: *mut WaveOutCapsW, cbwoc: u32) -> u32;
        fn waveOutOpen(
            phwo: *mut *mut c_void,
            u_device_id: u32,
            pwfx: *const WaveFormatEx,
            dw_callback: usize,
            dw_instance: usize,
            fdw_open: u32,
        ) -> u32;
        fn waveOutPrepareHeader(hwo: *mut c_void, pwh: *mut WaveHdr, cbwh: u32) -> u32;
        fn waveOutUnprepareHeader(hwo: *mut c_void, pwh: *mut WaveHdr, cbwh: u32) -> u32;
        fn waveOutWrite(hwo: *mut c_void, pwh: *mut WaveHdr, cbwh: u32) -> u32;
        fn waveOutReset(hwo: *mut c_void) -> u32;
        fn waveOutClose(hwo: *mut c_void) -> u32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateEventW(
            lp_event_attributes: *mut c_void,
            b_manual_reset: i32,
            b_initial_state: i32,
            lp_name: *const u16,
        ) -> isize;
        fn SetEvent(h_event: isize) -> i32;
        fn WaitForSingleObject(h_handle: isize, dw_milliseconds: u32) -> u32;
        fn CloseHandle(handle: isize) -> i32;
    }

    /// RAII wrapper around an auto-reset Win32 Event HANDLE for zero-poll audio wakeups.
    pub(super) struct WinEvent(isize);
    // SAFETY: Win32 Event HANDLEs are kernel objects safe to signal/wait across threads.
    unsafe impl Send for WinEvent {}
    unsafe impl Sync for WinEvent {}

    impl WinEvent {
        pub(super) fn new_auto_reset() -> Option<Self> {
            let h = unsafe { CreateEventW(ptr::null_mut(), 0, 0, ptr::null()) };
            if h == 0 { None } else { Some(Self(h)) }
        }
        pub(super) fn raw(&self) -> isize {
            self.0
        }
        pub(super) fn signal(&self) {
            unsafe { SetEvent(self.0); }
        }
        pub(super) fn wait_ms(&self, timeout_ms: u32) -> u32 {
            unsafe { WaitForSingleObject(self.0, timeout_ms) }
        }
    }

    impl Drop for WinEvent {
        fn drop(&mut self) {
            if self.0 != 0 {
                unsafe { CloseHandle(self.0); }
            }
        }
    }

    fn mono_pcm16_format(sample_rate: u32) -> WaveFormatEx {
        let block_align: u16 = 2;
        WaveFormatEx {
            w_format_tag: WAVE_FORMAT_PCM,
            n_channels: 1,
            n_samples_per_sec: sample_rate,
            n_avg_bytes_per_sec: sample_rate.saturating_mul(u32::from(block_align)),
            n_block_align: block_align,
            w_bits_per_sample: 16,
            cb_size: 0,
        }
    }

    struct WaveInGuard(*mut c_void);
    impl Drop for WaveInGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: Handle came from a successful waveInOpen.
                unsafe {
                    waveInStop(self.0);
                    waveInReset(self.0);
                    waveInClose(self.0);
                }
            }
        }
    }

    struct WaveOutGuard(*mut c_void);
    impl Drop for WaveOutGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: Handle came from a successful waveOutOpen.
                unsafe {
                    waveOutReset(self.0);
                    waveOutClose(self.0);
                }
            }
        }
    }

    pub fn list_input_devices() -> Vec<AudioDevice> {
        let count = unsafe { waveInGetNumDevs() };
        let mut out = Vec::with_capacity(count as usize);
        for id in 0..count {
            let mut caps = WaveInCapsW::default();
            let rc = unsafe {
                waveInGetDevCapsW(id as usize, &mut caps, size_of::<WaveInCapsW>() as u32)
            };
            if rc == MMSYSERR_NOERROR {
                let pname = caps.sz_pname;
                let channels = caps.w_channels;
                out.push(AudioDevice {
                    id,
                    name: decode_utf16_z(&pname).trim().to_string(),
                    channels,
                });
            }
        }
        out
    }

    pub fn list_output_devices() -> Vec<AudioDevice> {
        let count = unsafe { waveOutGetNumDevs() };
        let mut out = Vec::with_capacity(count as usize);
        for id in 0..count {
            let mut caps = WaveOutCapsW::default();
            let rc = unsafe {
                waveOutGetDevCapsW(id as usize, &mut caps, size_of::<WaveOutCapsW>() as u32)
            };
            if rc == MMSYSERR_NOERROR {
                let pname = caps.sz_pname;
                let channels = caps.w_channels;
                out.push(AudioDevice {
                    id,
                    name: decode_utf16_z(&pname).trim().to_string(),
                    channels,
                });
            }
        }
        out
    }

    pub fn record_pcm16(duration_ms: u32, sample_rate: u32) -> Result<Vec<i16>, String> {
        let dur_ms = duration_ms.clamp(50, 60_000);
        let sr = sample_rate.clamp(8_000, 48_000);
        let sample_count = ((u64::from(sr) * u64::from(dur_ms)) / 1000) as usize;
        let byte_len = sample_count * 2;
        if byte_len == 0 {
            return Ok(Vec::new());
        }

        let fmt = mono_pcm16_format(sr);
        let mut hwi: *mut c_void = ptr::null_mut();
        let rc = unsafe { waveInOpen(&mut hwi, WAVE_MAPPER, &fmt, 0, 0, CALLBACK_NULL) };
        if rc != MMSYSERR_NOERROR || hwi.is_null() {
            return Err(format!("waveInOpen failed (mmresult={rc})"));
        }
        let _guard = WaveInGuard(hwi);

        let mut buf = vec![0u8; byte_len];
        let mut hdr = WaveHdr {
            lp_data: buf.as_mut_ptr(),
            dw_buffer_length: byte_len as u32,
            ..WaveHdr::default()
        };
        let hdr_size = size_of::<WaveHdr>() as u32;

        let rc = unsafe { waveInPrepareHeader(hwi, &mut hdr, hdr_size) };
        if rc != MMSYSERR_NOERROR {
            return Err(format!("waveInPrepareHeader failed (mmresult={rc})"));
        }
        let rc = unsafe { waveInAddBuffer(hwi, &mut hdr, hdr_size) };
        if rc != MMSYSERR_NOERROR {
            unsafe {
                waveInUnprepareHeader(hwi, &mut hdr, hdr_size);
            }
            return Err(format!("waveInAddBuffer failed (mmresult={rc})"));
        }
        let rc = unsafe { waveInStart(hwi) };
        if rc != MMSYSERR_NOERROR {
            unsafe {
                waveInReset(hwi);
                waveInUnprepareHeader(hwi, &mut hdr, hdr_size);
            }
            return Err(format!("waveInStart failed (mmresult={rc})"));
        }

        let deadline = Instant::now() + Duration::from_millis(u64::from(dur_ms) + 1500);
        while Instant::now() < deadline {
            let flags = unsafe { ptr::read_volatile(ptr::addr_of!(hdr.dw_flags)) };
            if (flags & WHDR_DONE) != 0 {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }

        unsafe {
            waveInStop(hwi);
            waveInReset(hwi);
            waveInUnprepareHeader(hwi, &mut hdr, hdr_size);
        }

        let recorded_bytes = (hdr.dw_bytes_recorded as usize).min(buf.len());
        let recorded_samples = recorded_bytes / 2;
        let mut out = Vec::with_capacity(recorded_samples);
        for chunk in buf[..recorded_samples * 2].chunks_exact(2) {
            out.push(i16::from_le_bytes([chunk[0], chunk[1]]));
        }
        Ok(out)
    }

    pub fn play_pcm16(samples: &[i16], sample_rate: u32) -> Result<(), String> {
        if samples.is_empty() {
            return Ok(());
        }
        let sr = sample_rate.clamp(8_000, 48_000);
        let fmt = mono_pcm16_format(sr);
        let mut hwo: *mut c_void = ptr::null_mut();
        let rc = unsafe { waveOutOpen(&mut hwo, WAVE_MAPPER, &fmt, 0, 0, CALLBACK_NULL) };
        if rc != MMSYSERR_NOERROR || hwo.is_null() {
            return Err(format!("waveOutOpen failed (mmresult={rc})"));
        }
        let _guard = WaveOutGuard(hwo);

        let mut buf = Vec::with_capacity(samples.len() * 2);
        for &s in samples {
            buf.extend_from_slice(&s.to_le_bytes());
        }
        let mut hdr = WaveHdr {
            lp_data: buf.as_mut_ptr(),
            dw_buffer_length: buf.len() as u32,
            ..WaveHdr::default()
        };
        let hdr_size = size_of::<WaveHdr>() as u32;

        let rc = unsafe { waveOutPrepareHeader(hwo, &mut hdr, hdr_size) };
        if rc != MMSYSERR_NOERROR {
            return Err(format!("waveOutPrepareHeader failed (mmresult={rc})"));
        }
        let rc = unsafe { waveOutWrite(hwo, &mut hdr, hdr_size) };
        if rc != MMSYSERR_NOERROR {
            unsafe {
                waveOutUnprepareHeader(hwo, &mut hdr, hdr_size);
            }
            return Err(format!("waveOutWrite failed (mmresult={rc})"));
        }

        let expected_ms = ((samples.len() as u64) * 1000) / u64::from(sr);
        let deadline = Instant::now() + Duration::from_millis(expected_ms + 2000);
        while Instant::now() < deadline {
            let flags = unsafe { ptr::read_volatile(ptr::addr_of!(hdr.dw_flags)) };
            if (flags & WHDR_DONE) != 0 {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }

        unsafe {
            waveOutReset(hwo);
            waveOutUnprepareHeader(hwo, &mut hdr, hdr_size);
        }
        Ok(())
    }

    enum SpeakerCmd {
        Play(Vec<u8>),
        Clear,
        Shutdown,
    }

    /// Streaming 24 kHz mono PCM16 speaker queue with instant `waveOutReset` barge-in clear.
    pub struct AudioOutputStream {
        tx: std::sync::mpsc::Sender<SpeakerCmd>,
        playing: std::sync::Arc<std::sync::atomic::AtomicBool>,
        worker: Option<thread::JoinHandle<()>>,
    }

    impl AudioOutputStream {
        pub fn open(sample_rate: u32) -> Result<Self, String> {
            let sr = sample_rate.clamp(8_000, 48_000);
            let (tx, rx) = std::sync::mpsc::channel::<SpeakerCmd>();
            let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
            let playing = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let playing_c = std::sync::Arc::clone(&playing);

            let worker = thread::Builder::new()
                .name("hark-audio-out".to_string())
                .spawn(move || {
                    let fmt = mono_pcm16_format(sr);
                    let mut hwo: *mut c_void = ptr::null_mut();
                    let rc = unsafe { waveOutOpen(&mut hwo, WAVE_MAPPER, &fmt, 0, 0, CALLBACK_NULL) };
                    if rc != MMSYSERR_NOERROR || hwo.is_null() {
                        let _ = ready_tx.send(Err(format!("waveOutOpen failed (mmresult={rc})")));
                        return;
                    }
                    let _guard = WaveOutGuard(hwo);
                    let _ = ready_tx.send(Ok(()));

                    let hdr_size = size_of::<WaveHdr>() as u32;
                    let mut inflight: std::collections::VecDeque<(Box<WaveHdr>, Box<[u8]>)> =
                        std::collections::VecDeque::new();

                    let reap = |queue: &mut std::collections::VecDeque<(Box<WaveHdr>, Box<[u8]>)>| {
                        while let Some((hdr, _)) = queue.front() {
                            let flags = unsafe {
                                ptr::read_volatile(ptr::addr_of!(hdr.dw_flags))
                            };
                            if (flags & WHDR_DONE) == 0 {
                                break;
                            }
                            if let Some((mut done_hdr, _buf)) = queue.pop_front() {
                                unsafe {
                                    waveOutUnprepareHeader(hwo, &mut *done_hdr, hdr_size);
                                }
                            }
                        }
                    };
                    let clear_inflight = |queue: &mut std::collections::VecDeque<(Box<WaveHdr>, Box<[u8]>)>| {
                        unsafe {
                            waveOutReset(hwo);
                        }
                        while let Some((mut hdr, _buf)) = queue.pop_front() {
                            unsafe {
                                waveOutUnprepareHeader(hwo, &mut *hdr, hdr_size);
                            }
                        }
                        playing_c.store(false, std::sync::atomic::Ordering::Relaxed);
                    };
                    let mut last_played: Option<Instant> = None;

                    loop {
                        match rx.recv_timeout(Duration::from_millis(10)) {
                            Ok(SpeakerCmd::Play(bytes)) => {
                                reap(&mut inflight);
                                if bytes.is_empty() {
                                    continue;
                                }
                                let mut boxed = bytes.into_boxed_slice();
                                let mut hdr = Box::new(WaveHdr {
                                    lp_data: boxed.as_mut_ptr(),
                                    dw_buffer_length: boxed.len() as u32,
                                    ..WaveHdr::default()
                                });
                                let rc = unsafe { waveOutPrepareHeader(hwo, &mut *hdr, hdr_size) };
                                if rc != MMSYSERR_NOERROR {
                                    continue;
                                }
                                let rc = unsafe { waveOutWrite(hwo, &mut *hdr, hdr_size) };
                                if rc != MMSYSERR_NOERROR {
                                    unsafe {
                                        waveOutUnprepareHeader(hwo, &mut *hdr, hdr_size);
                                    }
                                    continue;
                                }
                                inflight.push_back((hdr, boxed));
                                last_played = Some(Instant::now());
                                playing_c.store(true, std::sync::atomic::Ordering::Relaxed);
                            }
                            Ok(SpeakerCmd::Clear) => {
                                clear_inflight(&mut inflight);
                                last_played = None;
                            }
                            Ok(SpeakerCmd::Shutdown)
                            | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                                clear_inflight(&mut inflight);
                                break;
                            }
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                                reap(&mut inflight);
                                if !inflight.is_empty() {
                                    last_played = Some(Instant::now());
                                    playing_c.store(true, std::sync::atomic::Ordering::Relaxed);
                                } else if last_played
                                    .map(|t| t.elapsed() >= Duration::from_millis(180))
                                    .unwrap_or(true)
                                {
                                    playing_c.store(false, std::sync::atomic::Ordering::Relaxed);
                                }
                            }
                        }
                    }
                })
                .map_err(|e| format!("spawn audio-out thread: {e}"))?;

            match ready_rx.recv() {
                Ok(Ok(())) => Ok(Self {
                    tx,
                    playing,
                    worker: Some(worker),
                }),
                Ok(Err(e)) => {
                    let _ = worker.join();
                    Err(e)
                }
                Err(_) => {
                    let _ = worker.join();
                    Err("audio-out thread exited during init".to_string())
                }
            }
        }

        /// Enqueues raw little-endian PCM16 bytes for immediate streaming playback.
        pub fn push_pcm16_le(&self, bytes: Vec<u8>) {
            let _ = self.tx.send(SpeakerCmd::Play(bytes));
        }

        /// Immediately flushes queued speaker audio via `waveOutReset()` (<5 ms barge-in).
        pub fn clear(&self) {
            let _ = self.tx.send(SpeakerCmd::Clear);
        }

        /// Returns true while audio buffers are playing or within the 180 ms echo tail.
        pub fn is_playing(&self) -> bool {
            self.playing.load(std::sync::atomic::Ordering::Relaxed)
        }
    }

    impl Drop for AudioOutputStream {
        fn drop(&mut self) {
            let _ = self.tx.send(SpeakerCmd::Shutdown);
            if let Some(h) = self.worker.take() {
                let _ = h.join();
            }
        }
    }

    /// Quad-buffered event-driven streaming 16 kHz mono PCM16 microphone capture (winmm default, WASAPI opt-in).
    pub struct AudioInputStream {
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        wake_event: Option<std::sync::Arc<WinEvent>>,
        wasapi: Option<crate::audio_wasapi::WasapiCaptureStream>,
        worker: Option<thread::JoinHandle<()>>,
    }

    impl AudioInputStream {
        pub fn start(
            sample_rate: u32,
            chunk_ms: u32,
            tx: std::sync::mpsc::Sender<Vec<u8>>,
        ) -> Result<Self, String> {
            let sr = sample_rate.clamp(8_000, 48_000);
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            if std::env::var("HARK_AUDIO_BACKEND")
                .map(|v| v.trim().eq_ignore_ascii_case("wasapi"))
                .unwrap_or(false)
            {
                if let Ok(w) = crate::audio_wasapi::WasapiCaptureStream::start(sr, chunk_ms, tx.clone()) {
                    return Ok(Self {
                        stop,
                        wake_event: None,
                        wasapi: Some(w),
                        worker: None,
                    });
                }
            }
            let chunk_bytes = super::pcm16_chunk_bytes(sr, chunk_ms);
            let stop_c = std::sync::Arc::clone(&stop);
            let wake_event = WinEvent::new_auto_reset().map(std::sync::Arc::new);
            let wake_c = wake_event.clone();
            let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();

            let worker = thread::Builder::new()
                .name("hark-audio-in".to_string())
                .spawn(move || {
                    let fmt = mono_pcm16_format(sr);
                    let mut hwi: *mut c_void = ptr::null_mut();
                    let (cb, flags) = match wake_c.as_ref() {
                        Some(ev) => (ev.raw() as usize, CALLBACK_EVENT),
                        None => (0, CALLBACK_NULL),
                    };
                    let rc = unsafe { waveInOpen(&mut hwi, WAVE_MAPPER, &fmt, cb, 0, flags) };
                    if rc != MMSYSERR_NOERROR || hwi.is_null() {
                        let _ = ready_tx.send(Err(format!("waveInOpen failed (mmresult={rc})")));
                        return;
                    }
                    let _guard = WaveInGuard(hwi);
                    let hdr_size = size_of::<WaveHdr>() as u32;

                    const RING_SLOTS: usize = 4;
                    let mut slots: Vec<(Box<WaveHdr>, Box<[u8]>)> = Vec::with_capacity(RING_SLOTS);
                    for _ in 0..RING_SLOTS {
                        let mut buf = vec![0u8; chunk_bytes].into_boxed_slice();
                        let mut hdr = Box::new(WaveHdr {
                            lp_data: buf.as_mut_ptr(),
                            dw_buffer_length: buf.len() as u32,
                            ..WaveHdr::default()
                        });
                        let rc = unsafe { waveInPrepareHeader(hwi, &mut *hdr, hdr_size) };
                        if rc != MMSYSERR_NOERROR {
                            for (mut prev, _) in slots {
                                unsafe {
                                    waveInUnprepareHeader(hwi, &mut *prev, hdr_size);
                                }
                            }
                            let _ = ready_tx
                                .send(Err(format!("waveInPrepareHeader failed (mmresult={rc})")));
                            return;
                        }
                        let rc = unsafe { waveInAddBuffer(hwi, &mut *hdr, hdr_size) };
                        if rc != MMSYSERR_NOERROR {
                            unsafe {
                                waveInUnprepareHeader(hwi, &mut *hdr, hdr_size);
                            }
                            for (mut prev, _) in slots {
                                unsafe {
                                    waveInUnprepareHeader(hwi, &mut *prev, hdr_size);
                                }
                            }
                            let _ = ready_tx
                                .send(Err(format!("waveInAddBuffer failed (mmresult={rc})")));
                            return;
                        }
                        slots.push((hdr, buf));
                    }

                    let rc = unsafe { waveInStart(hwi) };
                    if rc != MMSYSERR_NOERROR {
                        unsafe {
                            waveInReset(hwi);
                        }
                        for (mut hdr, _) in slots {
                            unsafe {
                                waveInUnprepareHeader(hwi, &mut *hdr, hdr_size);
                            }
                        }
                        let _ = ready_tx.send(Err(format!("waveInStart failed (mmresult={rc})")));
                        return;
                    }
                    let _ = ready_tx.send(Ok(()));

                    while !stop_c.load(std::sync::atomic::Ordering::Relaxed) {
                        let mut any_ready = false;
                        for (hdr, buf) in &mut slots {
                            let flags = unsafe {
                                ptr::read_volatile(ptr::addr_of!(hdr.dw_flags))
                            };
                            if (flags & WHDR_DONE) == 0 {
                                continue;
                            }
                            any_ready = true;
                            let recorded = (hdr.dw_bytes_recorded as usize).min(buf.len());
                            if recorded > 0 && tx.send(buf[..recorded].to_vec()).is_err() {
                                stop_c.store(true, std::sync::atomic::Ordering::Relaxed);
                                break;
                            }
                            hdr.dw_bytes_recorded = 0;
                            hdr.dw_flags &= !WHDR_DONE;
                            let _ = unsafe { waveInAddBuffer(hwi, &mut **hdr, hdr_size) };
                        }
                        if !any_ready {
                            match wake_c.as_ref() {
                                Some(ev) => { ev.wait_ms(100); }
                                None => thread::sleep(Duration::from_millis(5)),
                            }
                        }
                    }

                    unsafe {
                        waveInStop(hwi);
                        waveInReset(hwi);
                    }
                    for (mut hdr, _) in slots {
                        unsafe {
                            waveInUnprepareHeader(hwi, &mut *hdr, hdr_size);
                        }
                    }
                })
                .map_err(|e| format!("spawn audio-in thread: {e}"))?;

            match ready_rx.recv() {
                Ok(Ok(())) => Ok(Self {
                    stop,
                    wake_event,
                    wasapi: None,
                    worker: Some(worker),
                }),
                Ok(Err(e)) => {
                    let _ = worker.join();
                    Err(e)
                }
                Err(_) => {
                    let _ = worker.join();
                    Err("audio-in thread exited during init".to_string())
                }
            }
        }

        pub fn stop(&self) {
            self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            if let Some(ev) = self.wake_event.as_ref() {
                ev.signal();
            }
            if let Some(w) = self.wasapi.as_ref() {
                w.stop();
            }
        }
    }

    impl Drop for AudioInputStream {
        fn drop(&mut self) {
            self.stop();
            if let Some(h) = self.worker.take() {
                let _ = h.join();
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::AudioDevice;

    pub fn list_input_devices() -> Vec<AudioDevice> {
        Vec::new()
    }

    pub fn list_output_devices() -> Vec<AudioDevice> {
        Vec::new()
    }

    pub fn record_pcm16(_duration_ms: u32, _sample_rate: u32) -> Result<Vec<i16>, String> {
        Err("Windows audio I/O unavailable on this OS.".to_string())
    }

    pub fn play_pcm16(_samples: &[i16], _sample_rate: u32) -> Result<(), String> {
        Err("Windows audio I/O unavailable on this OS.".to_string())
    }

    pub struct AudioOutputStream;
    impl AudioOutputStream {
        pub fn open(_sample_rate: u32) -> Result<Self, String> {
            Err("Windows audio I/O unavailable on this OS.".to_string())
        }
        pub fn push_pcm16_le(&self, _bytes: Vec<u8>) {}
        pub fn clear(&self) {}
        pub fn is_playing(&self) -> bool { false }
    }

    pub struct AudioInputStream;
    impl AudioInputStream {
        pub fn start(
            _sample_rate: u32,
            _chunk_ms: u32,
            _tx: std::sync::mpsc::Sender<Vec<u8>>,
        ) -> Result<Self, String> {
            Err("Windows audio I/O unavailable on this OS.".to_string())
        }
        pub fn stop(&self) {}
    }
}

pub use imp::{AudioInputStream, AudioOutputStream};

/// Lists available Windows audio input (microphone) devices.
pub fn list_input_devices() -> Vec<AudioDevice> {
    imp::list_input_devices()
}

/// Lists available Windows audio output (speaker) devices.
pub fn list_output_devices() -> Vec<AudioDevice> {
    imp::list_output_devices()
}

/// Records mono PCM16 audio from the default Windows microphone for `duration_ms`.
pub fn record_pcm16(duration_ms: u32, sample_rate: u32) -> Result<Vec<i16>, String> {
    imp::record_pcm16(duration_ms, sample_rate)
}

/// Plays mono PCM16 audio through the default Windows speaker synchronously.
pub fn play_pcm16(samples: &[i16], sample_rate: u32) -> Result<(), String> {
    imp::play_pcm16(samples, sample_rate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_wav_pcm16_produces_valid_riff_header_and_payload() {
        let samples: [i16; 4] = [0, 16_384, -16_384, i16::MAX];
        let wav = encode_wav_pcm16(&samples, GEMINI_INPUT_RATE, 1);
        assert_eq!(wav.len(), 44 + 8);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(wav[4..8].try_into().unwrap()), 36 + 8);
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(u16::from_le_bytes(wav[20..22].try_into().unwrap()), 1); // PCM
        assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 1); // mono
        assert_eq!(
            u32::from_le_bytes(wav[24..28].try_into().unwrap()),
            GEMINI_INPUT_RATE
        );
        assert_eq!(u16::from_le_bytes(wav[34..36].try_into().unwrap()), 16); // 16-bit
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 8);
        assert_eq!(i16::from_le_bytes(wav[44..46].try_into().unwrap()), 0);
        assert_eq!(i16::from_le_bytes(wav[46..48].try_into().unwrap()), 16_384);
        assert_eq!(i16::from_le_bytes(wav[48..50].try_into().unwrap()), -16_384);
        assert_eq!(i16::from_le_bytes(wav[50..52].try_into().unwrap()), i16::MAX);
    }

    #[cfg(windows)]
    #[test]
    fn list_audio_devices_enumerates_without_panic() {
        let inputs = list_input_devices();
        let outputs = list_output_devices();
        println!("winmm inputs ({}): {:?}", inputs.len(), inputs);
        println!("winmm outputs ({}): {:?}", outputs.len(), outputs);
        for d in inputs.iter().chain(outputs.iter()) {
            assert!(!d.name.is_empty(), "device had empty name: {d:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn play_empty_pcm16_is_noop() {
        assert!(play_pcm16(&[], GEMINI_OUTPUT_RATE).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn win_event_wakes_waiter_immediately_without_polling() {
        let ev = std::sync::Arc::new(imp::WinEvent::new_auto_reset().expect("create event"));
        let ev_c = std::sync::Arc::clone(&ev);
        let start = std::time::Instant::now();
        let t = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(10));
            ev_c.signal();
        });
        let rc = ev.wait_ms(2_000);
        let elapsed = start.elapsed();
        t.join().expect("join");
        assert_eq!(rc, 0, "expected WAIT_OBJECT_0");
        assert!(elapsed < std::time::Duration::from_millis(500), "woke too slowly: {elapsed:?}");
    }
}
