//! Event-driven Windows WASAPI microphone capture with native `AudioCategory_Communications`
//! APO (OS/hardware AEC + NS) and optional `IAcousticEchoCancellationControl` reference binding.

use crate::audio_io::pcm16_chunk_bytes;
use std::sync::mpsc::Sender;

#[cfg(windows)]
mod imp {
    use super::pcm16_chunk_bytes;
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{self, Sender};
    use std::sync::Arc;
    use std::thread;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Media::Audio::{
        eCapture, eCommunications, eConsole, AudioCategory_Communications, AudioClientProperties,
        IAcousticEchoCancellationControl, IAudioCaptureClient, IAudioClient2, IMMDevice,
        IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT,
        AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
        AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
        AUDCLNT_STREAMOPTIONS_NONE, WAVEFORMATEX, WAVE_FORMAT_PCM,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
    };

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

    struct RawEvent(isize);
    // SAFETY: Win32 Event HANDLEs are kernel objects safe to signal/wait across threads.
    unsafe impl Send for RawEvent {}
    unsafe impl Sync for RawEvent {}

    impl RawEvent {
        fn new_auto_reset() -> Result<Self, String> {
            let h = unsafe { CreateEventW(std::ptr::null_mut(), 0, 0, std::ptr::null()) };
            if h == 0 {
                Err("CreateEventW returned null".to_string())
            } else {
                Ok(Self(h))
            }
        }
        fn as_handle(&self) -> HANDLE {
            HANDLE(self.0 as *mut c_void)
        }
        fn signal(&self) {
            unsafe {
                SetEvent(self.0);
            }
        }
        fn wait_ms(&self, timeout_ms: u32) {
            unsafe {
                WaitForSingleObject(self.0, timeout_ms);
            }
        }
    }

    impl Drop for RawEvent {
        fn drop(&mut self) {
            if self.0 != 0 {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    /// Event-driven WASAPI capture stream configured for Windows Communications APO + AEC.
    pub struct WasapiCaptureStream {
        stop: Arc<AtomicBool>,
        wake: Arc<RawEvent>,
        aec_control_active: bool,
        worker: Option<thread::JoinHandle<()>>,
    }

    impl WasapiCaptureStream {
        /// Starts 16 kHz (or `sample_rate`) mono PCM16 capture, emitting `chunk_ms` byte buffers to `tx`.
        pub fn start(sample_rate: u32, chunk_ms: u32, tx: Sender<Vec<u8>>) -> Result<Self, String> {
            let sr = sample_rate.clamp(8_000, 48_000);
            let chunk_bytes = pcm16_chunk_bytes(sr, chunk_ms);
            let stop = Arc::new(AtomicBool::new(false));
            let stop_c = Arc::clone(&stop);
            let wake = Arc::new(RawEvent::new_auto_reset()?);
            let wake_c = Arc::clone(&wake);
            let (ready_tx, ready_rx) = mpsc::channel::<Result<bool, String>>();

            let worker = thread::Builder::new()
                .name("hark-wasapi-in".to_string())
                .spawn(move || {
                    let _hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                    let init = unsafe { init_wasapi_capture(sr, wake_c.as_handle()) };
                    let (audio_client, capture, aec_active) = match init {
                        Ok(v) => v,
                        Err(e) => {
                            let _ = ready_tx.send(Err(e));
                            return;
                        }
                    };
                    let _ = ready_tx.send(Ok(aec_active));

                    let mut accum: Vec<u8> = Vec::with_capacity(chunk_bytes * 2);
                    while !stop_c.load(Ordering::Relaxed) {
                        wake_c.wait_ms(100);
                        if stop_c.load(Ordering::Relaxed) {
                            break;
                        }
                        loop {
                            let pkt_frames = unsafe { capture.GetNextPacketSize().unwrap_or(0) };
                            if pkt_frames == 0 {
                                break;
                            }
                            let mut data_ptr: *mut u8 = std::ptr::null_mut();
                            let mut frames_read: u32 = 0;
                            let mut flags: u32 = 0;
                            let got = unsafe {
                                capture.GetBuffer(
                                    &mut data_ptr,
                                    &mut frames_read,
                                    &mut flags,
                                    None,
                                    None,
                                )
                            };
                            if got.is_err() {
                                break;
                            }
                            let byte_len = (frames_read as usize) * 2;
                            let silent = (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0
                                || data_ptr.is_null();
                            if silent {
                                accum.resize(accum.len() + byte_len, 0);
                            } else {
                                let slice = unsafe { std::slice::from_raw_parts(data_ptr, byte_len) };
                                accum.extend_from_slice(slice);
                            }
                            let _ = unsafe { capture.ReleaseBuffer(frames_read) };

                            while accum.len() >= chunk_bytes {
                                let chunk: Vec<u8> = accum.drain(..chunk_bytes).collect();
                                if tx.send(chunk).is_err() {
                                    stop_c.store(true, Ordering::Relaxed);
                                    break;
                                }
                            }
                            if stop_c.load(Ordering::Relaxed) {
                                break;
                            }
                        }
                    }
                    let _ = unsafe { audio_client.Stop() };
                })
                .map_err(|e| format!("spawn wasapi-in thread: {e}"))?;

            match ready_rx.recv() {
                Ok(Ok(aec_control_active)) => Ok(Self {
                    stop,
                    wake,
                    aec_control_active,
                    worker: Some(worker),
                }),
                Ok(Err(e)) => {
                    let _ = worker.join();
                    Err(e)
                }
                Err(_) => {
                    let _ = worker.join();
                    Err("wasapi-in thread exited during init".to_string())
                }
            }
        }

        /// Returns true if the endpoint exposed `IAcousticEchoCancellationControl` for reference binding.
        pub fn aec_control_active(&self) -> bool {
            self.aec_control_active
        }

        /// Signals the capture loop to stop immediately.
        pub fn stop(&self) {
            self.stop.store(true, Ordering::Relaxed);
            self.wake.signal();
        }
    }

    impl Drop for WasapiCaptureStream {
        fn drop(&mut self) {
            self.stop();
            if let Some(h) = self.worker.take() {
                let _ = h.join();
            }
        }
    }

    /// Initializes shared-mode WASAPI capture in `AudioCategory_Communications` with OS SRC to mono PCM16.
    unsafe fn init_wasapi_capture(
        sample_rate: u32,
        event_handle: HANDLE,
    ) -> Result<(IAudioClient2, IAudioCaptureClient, bool), String> {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| format!("WASAPI MMDeviceEnumerator failed: {e}"))?;
        let device: IMMDevice = enumerator
            .GetDefaultAudioEndpoint(eCapture, eCommunications)
            .or_else(|_| enumerator.GetDefaultAudioEndpoint(eCapture, eConsole))
            .map_err(|e| format!("No default audio capture device: {e}"))?;
        let audio_client: IAudioClient2 = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| format!("IAudioClient2 activate failed: {e}"))?;

        let props = AudioClientProperties {
            cbSize: size_of::<AudioClientProperties>() as u32,
            bIsOffload: false.into(),
            eCategory: AudioCategory_Communications,
            Options: AUDCLNT_STREAMOPTIONS_NONE,
        };
        // Best-effort: opt into Windows Communications APO (OS/hardware AEC + noise suppression).
        let _ = audio_client.SetClientProperties(&props);

        let block_align: u16 = 2;
        let fmt = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: sample_rate,
            nAvgBytesPerSec: sample_rate.saturating_mul(u32::from(block_align)),
            nBlockAlign: block_align,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        // 100 ms shared buffer in 100-ns units; packets arrive every OS period (~10 ms).
        audio_client
            .Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 1_000_000, 0, &fmt, None)
            .map_err(|e| format!("WASAPI capture Initialize failed: {e}"))?;
        audio_client
            .SetEventHandle(event_handle)
            .map_err(|e| format!("WASAPI SetEventHandle failed: {e}"))?;

        let aec_active = match audio_client.GetService::<IAcousticEchoCancellationControl>() {
            Ok(aec) => aec
                .SetEchoCancellationRenderEndpoint(PCWSTR::null())
                .is_ok(),
            Err(_) => false,
        };

        let capture: IAudioCaptureClient = audio_client
            .GetService()
            .map_err(|e| format!("IAudioCaptureClient GetService failed: {e}"))?;
        audio_client
            .Start()
            .map_err(|e| format!("WASAPI capture Start failed: {e}"))?;

        Ok((audio_client, capture, aec_active))
    }
}

#[cfg(not(windows))]
mod imp {
    use std::sync::mpsc::Sender;

    pub struct WasapiCaptureStream;
    impl WasapiCaptureStream {
        pub fn start(_sample_rate: u32, _chunk_ms: u32, _tx: Sender<Vec<u8>>) -> Result<Self, String> {
            Err("Windows WASAPI capture unavailable on this OS.".to_string())
        }
        pub fn aec_control_active(&self) -> bool {
            false
        }
        pub fn stop(&self) {}
    }
}

pub use imp::WasapiCaptureStream;

/// Starts a WASAPI Communications-category capture stream delivering `chunk_ms` mono PCM16 chunks.
pub fn start_wasapi_capture(
    sample_rate: u32,
    chunk_ms: u32,
    tx: Sender<Vec<u8>>,
) -> Result<WasapiCaptureStream, String> {
    WasapiCaptureStream::start(sample_rate, chunk_ms, tx)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::audio::pcm16_le_rms;
    use crate::audio_io::{AudioInputStream, DEFAULT_CHUNK_MS, GEMINI_INPUT_RATE};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    /// Measures chunk count, inter-chunk p50/p95/max ms, and mean RMS over `target_chunks` 40 ms chunks.
    fn measure_stream(rx: &mpsc::Receiver<Vec<u8>>, target_chunks: usize) -> (usize, u128, u128, u128, u64) {
        let mut intervals_us: Vec<u128> = Vec::with_capacity(target_chunks);
        let mut rms_sum: u64 = 0;
        let mut prev = Instant::now();
        let mut count = 0usize;
        let deadline = Instant::now() + Duration::from_millis((target_chunks as u64) * 80 + 1000);
        while count < target_chunks && Instant::now() < deadline {
            if let Ok(chunk) = rx.recv_timeout(Duration::from_millis(250)) {
                let now = Instant::now();
                if count > 0 {
                    intervals_us.push(now.duration_since(prev).as_micros());
                }
                prev = now;
                rms_sum += u64::from(pcm16_le_rms(&chunk));
                count += 1;
            }
        }
        intervals_us.sort_unstable();
        let pct = |p: usize| -> u128 {
            if intervals_us.is_empty() {
                0
            } else {
                let idx = ((intervals_us.len() - 1) * p) / 100;
                intervals_us[idx] / 1000
            }
        };
        let avg_rms = if count > 0 { rms_sum / count as u64 } else { 0 };
        (count, pct(50), pct(95), pct(100), avg_rms)
    }

    #[test]
    #[ignore = "live audio A/B bench: compares winmm vs WASAPI capture jitter and AEC on real hardware"]
    fn bench_winmm_vs_wasapi_capture() {
        let (tx_w, rx_w) = mpsc::channel();
        let winmm = AudioInputStream::start(GEMINI_INPUT_RATE, DEFAULT_CHUNK_MS, tx_w)
            .expect("winmm start");
        let (wc, wp50, wp95, wmax, wrms) = measure_stream(&rx_w, 25);
        drop(winmm);
        println!(
            "BENCH_WINMM   chunks={wc} p50_ms={wp50} p95_ms={wp95} max_ms={wmax} avg_rms={wrms}"
        );

        let (tx_a, rx_a) = mpsc::channel();
        let wasapi = WasapiCaptureStream::start(GEMINI_INPUT_RATE, DEFAULT_CHUNK_MS, tx_a)
            .expect("wasapi start");
        let aec = wasapi.aec_control_active();
        let (ac, ap50, ap95, amax, arms) = measure_stream(&rx_a, 25);
        drop(wasapi);
        println!(
            "BENCH_WASAPI  chunks={ac} p50_ms={ap50} p95_ms={ap95} max_ms={amax} avg_rms={arms} aec_control_active={aec}"
        );

        assert!(wc >= 20, "winmm captured too few chunks: {wc}");
        assert!(ac >= 20, "wasapi captured too few chunks: {ac}");
    }
}
