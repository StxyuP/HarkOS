use super::*;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

fn resume_handle_path() -> PathBuf {
    crate::data_dir().join("live_resume_handle.json")
}

/// Persists the latest resumable Gemini Live handle to disk with a timestamp.
pub(super) fn save_persisted_resume_handle(handle: &str) {
    let h = handle.trim();
    if h.is_empty() {
        return;
    }
    let path = resume_handle_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let body = json!({ "handle": h, "saved_at": now }).to_string();
    let _ = std::fs::write(path, body);
}

/// Deletes any stale persisted Gemini Live resume handle from disk.
pub fn clear_persisted_resume_handle() {
    let _ = std::fs::remove_file(resume_handle_path());
}

/// Loads a persisted Gemini Live resume handle if it is fresher than `max_age_secs`.
pub(super) fn load_persisted_resume_handle(max_age_secs: u64) -> Option<String> {
    let raw = std::fs::read_to_string(resume_handle_path()).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    let handle = val.get("handle")?.as_str()?.trim();
    let saved_at = val.get("saved_at")?.as_u64()?;
    if handle.is_empty() {
        return None;
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if now.saturating_sub(saved_at) <= max_age_secs {
        Some(handle.to_string())
    } else {
        None
    }
}

/// Default RMS threshold above which user speech breaks through active speaker playback.
const DEFAULT_ECHO_BARGE_IN_RMS: u16 = 1400;
/// Soft attenuation divisor applied to low-energy bleed instead of hard digital zeroing.
const ECHO_ATTENUATE_DIV: i32 = 4;
/// Number of trailing chunks kept unattenuated after speech crosses the barge-in threshold.
const ECHO_HANGOVER_CHUNKS: u8 = 4;
/// Consecutive speech chunks (~80 ms at 40 ms/chunk) required before local barge-in speaker clear.
const LOCAL_BARGE_IN_CHUNKS: u8 = 2;
/// Quiet idle chunks needed to warm up the adaptive ambient noise floor.
const NOISE_FLOOR_WARMUP_CHUNKS: u16 = 10;
/// Minimum interval between barge-in RMS diagnostic log lines.
const ECHO_LOG_INTERVAL: Duration = Duration::from_millis(500);

/// Resolves the active barge-in RMS threshold from `HARK_ECHO_BARGE_IN_RMS` or the default.
pub(super) fn resolved_echo_barge_in_rms() -> u16 {
    std::env::var("HARK_ECHO_BARGE_IN_RMS")
        .ok()
        .and_then(|s| s.trim().parse::<u16>().ok())
        .map(|v| v.clamp(200, 16_000))
        .unwrap_or(DEFAULT_ECHO_BARGE_IN_RMS)
}

/// Returns true unless `HARK_LOCAL_BARGE_IN` explicitly disables local `<80 ms` playback clear.
fn local_barge_in_enabled() -> bool {
    match std::env::var("HARK_LOCAL_BARGE_IN") {
        Ok(v) => !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "off" | "no"),
        Err(_) => true,
    }
}

/// Computes root-mean-square amplitude of a mono little-endian PCM16 chunk.
pub(super) fn pcm16_rms(pcm: &[u8]) -> u16 {
    crate::audio::pcm16_le_rms(pcm)
}

/// Soft-attenuates every little-endian PCM16 sample by `div` without clamping speech edges to zero.
fn attenuate_pcm16(pcm: &[u8], div: i32) -> Vec<u8> {
    let d = div.max(1);
    let mut out = Vec::with_capacity(pcm.len());
    let (pairs, tail) = pcm.as_chunks::<2>();
    for &b in pairs {
        let s = i32::from(i16::from_le_bytes(b)) / d;
        out.extend_from_slice(&(s as i16).to_le_bytes());
    }
    if let Some(&last) = tail.first() {
        out.push(last);
    }
    out
}

/// Result of running one mic chunk through `EchoGate`.
pub(super) struct EchoGateDecision {
    pub(super) pcm: Vec<u8>,
    pub(super) triggered_rms: Option<u16>,
    pub(super) local_barge_in_clear: bool,
}

/// Stateful barge-in gate using adaptive noise-floor tracking, soft attenuation, hangover framing, and sustained-speech local clear.
pub(super) struct EchoGate {
    threshold: u16,
    hangover: u8,
    sustained_speech: u8,
    noise_floor: f32,
    idle_samples: u16,
    last_log: Option<Instant>,
}

impl EchoGate {
    /// Creates an echo gate configured with `threshold` RMS.
    pub(super) fn new(threshold: u16) -> Self {
        Self {
            threshold,
            hangover: 0,
            sustained_speech: 0,
            noise_floor: 0.0,
            idle_samples: 0,
            last_log: None,
        }
    }

    /// Returns the effective barge-in RMS threshold after ambient noise-floor adaptation.
    pub(super) fn effective_threshold(&self) -> u16 {
        if self.idle_samples < NOISE_FLOOR_WARMUP_CHUNKS {
            return self.threshold;
        }
        // Raise threshold in noisy rooms (>3x floor) while allowing softer barge-in (down to 50% base, min 700) in quiet rooms.
        let scaled = (self.noise_floor * 3.2).round() as u16;
        let quiet_floor = (self.threshold / 2).max(700).min(self.threshold);
        scaled.clamp(quiet_floor, self.threshold.max(4_500))
    }

    /// Passes speech and hangover edges untouched; softly attenuates quiet speaker bleed and flags sustained barge-in.
    pub(super) fn filter_decision(&mut self, pcm: Vec<u8>, speaker_playing: bool) -> EchoGateDecision {
        let rms = pcm16_rms(&pcm);
        if !speaker_playing {
            self.hangover = 0;
            self.sustained_speech = 0;
            if rms < self.threshold {
                if self.idle_samples == 0 {
                    self.noise_floor = f32::from(rms);
                } else {
                    self.noise_floor = self.noise_floor * 0.9 + f32::from(rms) * 0.1;
                }
                self.idle_samples = self.idle_samples.saturating_add(1);
            }
            return EchoGateDecision {
                pcm,
                triggered_rms: None,
                local_barge_in_clear: false,
            };
        }
        let eff = self.effective_threshold();
        if rms >= eff {
            self.hangover = ECHO_HANGOVER_CHUNKS;
            self.sustained_speech = self.sustained_speech.saturating_add(1);
            let local_barge_in_clear = self.sustained_speech >= LOCAL_BARGE_IN_CHUNKS
                || rms >= eff.saturating_mul(2);
            if local_barge_in_clear {
                self.sustained_speech = 0;
            }
            let emit = self
                .last_log
                .map(|t| t.elapsed() >= ECHO_LOG_INTERVAL)
                .unwrap_or(true);
            let triggered_rms = if emit {
                self.last_log = Some(Instant::now());
                Some(rms)
            } else {
                None
            };
            return EchoGateDecision {
                pcm,
                triggered_rms,
                local_barge_in_clear,
            };
        }
        self.sustained_speech = 0;
        if self.hangover > 0 {
            self.hangover -= 1;
            return EchoGateDecision {
                pcm,
                triggered_rms: None,
                local_barge_in_clear: false,
            };
        }
        EchoGateDecision {
            pcm: attenuate_pcm16(&pcm, ECHO_ATTENUATE_DIV),
            triggered_rms: None,
            local_barge_in_clear: false,
        }
    }

    /// Backwards-compatible tuple view of `filter_decision`.
    #[cfg(test)]
    pub(super) fn filter(&mut self, pcm: Vec<u8>, speaker_playing: bool) -> (Vec<u8>, Option<u16>) {
        let d = self.filter_decision(pcm, speaker_playing);
        (d.pcm, d.triggered_rms)
    }
}

/// Stateless echo-gate helper using the default barge-in RMS threshold.
#[cfg(test)]
pub(super) fn gate_mic_echo(pcm: Vec<u8>, speaker_playing: bool) -> Vec<u8> {
    let mut gate = EchoGate::new(DEFAULT_ECHO_BARGE_IN_RMS);
    gate.filter(pcm, speaker_playing).0
}

/// Reconnect decision produced after one `drive_transport_outcome` exit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ReconnectAction {
    /// Reconnect while preserving the existing `resume_handle`.
    ReconnectKeepHandle { backoff_ms: u64 },
    /// Clear a stale/rejected `resume_handle` and reconnect as a fresh session.
    ClearHandleAndReconnect { backoff_ms: u64 },
    /// Rotate to the next API key in the pool after `backoff_ms`.
    RotateKey { backoff_ms: u64 },
    /// Terminate the session loop and optionally notify the UI.
    Disconnect(Option<String>),
}

/// Pure reconnect policy: preserves `resume_handle` on mid-session drops and retries pre-setup resume twice before clearing.
pub(super) fn decide_reconnect(
    exit: &TransportExit,
    stop_requested: bool,
    has_resume_handle: bool,
    resume_retries: &mut u8,
    consecutive_failures: &mut usize,
    key_count: usize,
) -> ReconnectAction {
    if stop_requested || matches!(exit, TransportExit::Stopped) {
        return ReconnectAction::Disconnect(None);
    }
    match exit {
        TransportExit::GoAway => {
            *resume_retries = 0;
            *consecutive_failures = 0;
            ReconnectAction::ReconnectKeepHandle { backoff_ms: 0 }
        }
        TransportExit::Closed { setup_ready: true } => {
            if has_resume_handle {
                *resume_retries = 0;
                *consecutive_failures = 0;
                ReconnectAction::ReconnectKeepHandle { backoff_ms: 300 }
            } else {
                ReconnectAction::Disconnect(Some(
                    "เซิร์ฟเวอร์ Gemini Live ปิดการเชื่อมต่อ".to_string(),
                ))
            }
        }
        TransportExit::Error { setup_ready: true, reason } => {
            if has_resume_handle {
                *resume_retries = 0;
                *consecutive_failures = 0;
                ReconnectAction::ReconnectKeepHandle { backoff_ms: 300 }
            } else {
                *consecutive_failures += 1;
                if *consecutive_failures < key_count {
                    ReconnectAction::RotateKey { backoff_ms: 250 }
                } else {
                    ReconnectAction::Disconnect(Some(reason.clone()))
                }
            }
        }
        TransportExit::Closed { setup_ready: false } => {
            if has_resume_handle {
                if *resume_retries < 2 {
                    *resume_retries += 1;
                    let backoff_ms = if *resume_retries == 1 { 400 } else { 1000 };
                    ReconnectAction::ReconnectKeepHandle { backoff_ms }
                } else {
                    *resume_retries = 0;
                    ReconnectAction::ClearHandleAndReconnect { backoff_ms: 250 }
                }
            } else {
                ReconnectAction::Disconnect(Some(
                    "เซิร์ฟเวอร์ Gemini Live ปิดการเชื่อมต่อ".to_string(),
                ))
            }
        }
        TransportExit::Error { setup_ready: false, reason } => {
            if has_resume_handle {
                if *resume_retries < 2 {
                    *resume_retries += 1;
                    let backoff_ms = if *resume_retries == 1 { 400 } else { 1000 };
                    ReconnectAction::ReconnectKeepHandle { backoff_ms }
                } else {
                    *resume_retries = 0;
                    ReconnectAction::ClearHandleAndReconnect { backoff_ms: 250 }
                }
            } else {
                *consecutive_failures += 1;
                if *consecutive_failures < key_count {
                    ReconnectAction::RotateKey { backoff_ms: 250 }
                } else {
                    ReconnectAction::Disconnect(Some(reason.clone()))
                }
            }
        }
        TransportExit::Stopped => ReconnectAction::Disconnect(None),
    }
}

/// Handle to a running background native Gemini Live session.
pub struct LiveSessionHandle {
    stop: Arc<AtomicBool>,
    model: String,
    voice: String,
    screen_stream_mode: crate::screen_watch::ScreenStreamMode,
    screen_telemetry: Arc<crate::screen_watch::ScreenStreamTelemetry>,
    resume_handle: Arc<Mutex<Option<String>>>,
    mic_worker: Option<thread::JoinHandle<()>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl LiveSessionHandle {
    pub fn is_running(&self) -> bool {
        !self.stop.load(Ordering::Relaxed)
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn voice(&self) -> &str {
        &self.voice
    }

    pub fn has_resume_handle(&self) -> bool {
        self.resume_handle
            .lock()
            .map(|g| g.is_some())
            .unwrap_or(false)
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.mic_worker.take() {
            let _ = h.join();
        }
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

impl Drop for LiveSessionHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Starts a full native Gemini Live voice session with a single API key.
pub fn start_live_session(
    api_key: String,
    cfg: LiveConfig,
    event_tx: Option<mpsc::Sender<LiveEvent>>,
) -> Result<LiveSessionHandle, String> {
    let keys = if api_key.trim().is_empty() {
        Vec::new()
    } else {
        vec![api_key]
    };
    start_live_session_with_keys(keys, cfg, event_tx)
}

/// Starts a full native Gemini Live voice session with automatic key-pool rotation on connect/upgrade failure.
pub fn start_live_session_with_keys(
    api_keys: Vec<String>,
    mut cfg: LiveConfig,
    event_tx: Option<mpsc::Sender<LiveEvent>>,
) -> Result<LiveSessionHandle, String> {
    let api_keys: Vec<String> = api_keys
        .into_iter()
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
        .collect();
    if api_keys.is_empty() {
        return Err("GEMINI_API_KEY is required to start a live session.".to_string());
    }
    let speaker = Arc::new(AudioOutputStream::open(GEMINI_OUTPUT_RATE)?);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_c = Arc::clone(&stop);
    let model = cfg.model.clone();
    let voice = cfg.voice.clone();

    if cfg.resume_handle.is_none() {
        // Reuse persisted session handle if fresher than 50 min (below Gemini Live's 1h idle eviction).
        cfg.resume_handle = load_persisted_resume_handle(3000);
    }

    if cfg.active_window.is_none() {
        if let Ok(win) = win32_native::active_window() {
            if !win.title.is_empty()
                && !win.title.to_lowercase().contains("harkos")
                && !crate::privacy_mask::is_window_title_excluded(&win.title)
            {
                cfg.active_window = Some(win.title);
            }
        }
    }

    // Inject compact local context (durable User Profile, active Pending Handoff, Call Continuity).
    let profile_ctx = crate::tools::recall_memory::build_default_profile_context(600);
    let handoff_ctx = crate::handoff::build_default_handoff_context();
    let continuity_ctx = crate::live::continuity::build_default_call_context(3, "native-live");
    for block in [profile_ctx, handoff_ctx, continuity_ctx] {
        if !block.is_empty() {
            if cfg.system_instruction.trim().is_empty() {
                cfg.system_instruction = block;
            } else {
                cfg.system_instruction = format!("{}\n\n{}", cfg.system_instruction.trim(), block);
            }
        }
    }

    let (out_tx, out_rx) = mpsc::channel::<String>();
    let (mic_tx, mic_rx) = mpsc::channel::<Vec<u8>>();
    let _mic = AudioInputStream::start(GEMINI_INPUT_RATE, DEFAULT_CHUNK_MS, mic_tx)?;

    let processor = LiveEventProcessor::new(
        Arc::clone(&speaker),
        out_tx.clone(),
        event_tx.clone(),
        cfg.enable_non_blocking,
    );
    let resume_slot = Arc::clone(&processor.resume_handle);
    let collector_mic = processor.collector();
    let collector_ws = processor.collector();
    let screen_slot = processor.screen_frame_slot();
    let screen_activity = processor.screen_activity();
    let screen_telemetry = processor.screen_telemetry();
    let effective_stream_mode = match std::env::var("HARK_SCREEN_STREAM_MODE") {
        Ok(raw) if !raw.trim().is_empty() => crate::screen_watch::ScreenStreamMode::parse(&raw)?,
        _ => cfg.screen_stream_mode,
    };
    cfg.screen_stream_mode = effective_stream_mode;
    let stream_cfg = crate::screen_watch::ScreenStreamConfig::from_settings(
        effective_stream_mode,
        cfg.screen_stream_max_width,
        cfg.screen_stream_cooldown_ms,
    );
    if let Some(ref w) = cfg.active_window {
        collector_mic.note_window(w);
    }

    // Forward mic chunks, ambient active-window changes, and fired proactive events into `out_tx`.
    let stop_mic = Arc::clone(&stop);
    let out_tx_mic = out_tx.clone();
    let speaker_mic = Arc::clone(&speaker);
    let initial_win = cfg.active_window.clone().unwrap_or_default();
    let proactive_rx = crate::events::subscribe();
    let mic_worker = thread::Builder::new()
        .name("hark-live-mic-pump".to_string())
        .spawn(move || {
            let _keep_mic_alive = _mic;
            let mut last_win = initial_win;
            let mut last_win_check = Instant::now();
            let mut duck = crate::win_com::AudioDuckGuard::new();
            let mut last_spoke_at: Option<Instant> = None;
            let echo_threshold = resolved_echo_barge_in_rms();
            let local_barge_in = local_barge_in_enabled();
            let mut echo_gate = EchoGate::new(echo_threshold);
            while !stop_mic.load(Ordering::Relaxed) {
                let playing = speaker_mic.is_playing();
                if playing {
                    duck.duck_other_apps(0.25);
                    last_spoke_at = Some(Instant::now());
                } else if let Some(ts) = last_spoke_at {
                    if ts.elapsed() >= Duration::from_millis(450) {
                        duck.restore();
                        last_spoke_at = None;
                    }
                }
                match mic_rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(pcm) => {
                        let decision = echo_gate.filter_decision(pcm, playing);
                        if local_barge_in && decision.local_barge_in_clear {
                            speaker_mic.clear();
                        }
                        if let Some(rms) = decision.triggered_rms {
                            let eff = echo_gate.effective_threshold();
                            eprintln!(
                                "[live] barge_in_pass rms={rms} threshold={eff} local_clear={}",
                                local_barge_in && decision.local_barge_in_clear
                            );
                        }
                        let msg = build_audio_chunk_message(&decision.pcm, GEMINI_INPUT_RATE);
                        if out_tx_mic.send(msg.to_string()).is_err() {
                            break;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
                while let Ok(ev) = proactive_rx.try_recv() {
                    let text = if ev.detail.is_empty() {
                        format!("[Background event ({}): {}]", ev.kind, ev.title)
                    } else {
                        format!("[Background event ({}): {} — {}]", ev.kind, ev.title, ev.detail)
                    };
                    let _ = out_tx_mic.send(build_silent_context_message(&text).to_string());
                }
                if last_win_check.elapsed() >= Duration::from_millis(1500) {
                    last_win_check = Instant::now();
                    if let Ok(win) = win32_native::active_window() {
                        if !win.title.is_empty()
                            && !win.title.to_lowercase().contains("harkos")
                            && !crate::privacy_mask::is_window_title_excluded(&win.title)
                            && win.title != last_win
                        {
                            last_win = win.title.clone();
                            collector_mic.note_window(&last_win);
                            let ctx = build_ambient_context_message(&last_win);
                            let _ = out_tx_mic.send(ctx.to_string());
                        }
                    }
                }
            }
        })
        .ok();

    let stop_watch = Arc::clone(&stop);
    let out_tx_watch = out_tx.clone();
    let watch_initial_win = cfg.active_window.clone().unwrap_or_default();
    let stream_ctx = Some(crate::screen_watch::WatchStreamContext {
        cfg: stream_cfg,
        initial_window: watch_initial_win,
        slot: screen_slot,
        activity: screen_activity,
        telemetry: Arc::clone(&screen_telemetry),
    });
    let _watch_worker = thread::Builder::new()
        .name("hark-screen-watch".to_string())
        .spawn(move || {
            crate::screen_watch::run_watch_loop(
                stop_watch,
                crate::screen_watch::DEFAULT_DEBOUNCE,
                stream_ctx,
                |change| {
                    let _ = out_tx_watch.send(build_silent_context_message(&change.to_context_line()).to_string());
                },
            );
        })
        .ok();

    let worker = thread::Builder::new()
        .name("hark-live-ws".to_string())
        .spawn(move || {
            let mut key_idx: usize = 0;
            let mut consecutive_failures: usize = 0;
            let mut resume_retries: u8 = 0;
            while !stop_c.load(Ordering::Relaxed) {
                if let Some(h) = processor.latest_resume_handle() {
                    cfg.resume_handle = Some(h);
                }
                let path = live_ws_path(&api_keys[key_idx]);
                let mut ws = match connect_tls(
                    GEMINI_LIVE_HOST,
                    GEMINI_LIVE_PORT,
                    &path,
                    &[],
                    Duration::from_secs(8),
                ) {
                    Ok(c) => {
                        consecutive_failures = 0;
                        c
                    }
                    Err(err) => {
                        consecutive_failures += 1;
                        if consecutive_failures < api_keys.len() && !stop_c.load(Ordering::Relaxed) {
                            key_idx = (key_idx + 1) % api_keys.len();
                            thread::sleep(Duration::from_millis(250));
                            continue;
                        }
                        if let Some(tx) = &event_tx {
                            let _ = tx.send(LiveEvent::Disconnected { reason: err });
                        }
                        break;
                    }
                };
                let exit = drive_transport_outcome(
                    &mut ws,
                    &cfg,
                    &processor,
                    &out_rx,
                    &stop_c,
                    KeepaliveConfig::default(),
                );
                let has_handle = cfg.resume_handle.is_some() || processor.latest_resume_handle().is_some();
                match decide_reconnect(
                    &exit,
                    stop_c.load(Ordering::Relaxed),
                    has_handle,
                    &mut resume_retries,
                    &mut consecutive_failures,
                    api_keys.len(),
                ) {
                    ReconnectAction::ReconnectKeepHandle { backoff_ms } => {
                        if backoff_ms > 0 {
                            thread::sleep(Duration::from_millis(backoff_ms));
                        }
                        continue;
                    }
                    ReconnectAction::ClearHandleAndReconnect { backoff_ms } => {
                        cfg.resume_handle = None;
                        processor.clear_resume_handle();
                        clear_persisted_resume_handle();
                        if backoff_ms > 0 {
                            thread::sleep(Duration::from_millis(backoff_ms));
                        }
                        continue;
                    }
                    ReconnectAction::RotateKey { backoff_ms } => {
                        key_idx = (key_idx + 1) % api_keys.len();
                        if backoff_ms > 0 {
                            thread::sleep(Duration::from_millis(backoff_ms));
                        }
                        continue;
                    }
                    ReconnectAction::Disconnect(reason) => {
                        if let (Some(tx), Some(msg)) = (&event_tx, reason) {
                            let _ = tx.send(LiveEvent::Disconnected { reason: msg });
                        }
                        break;
                    }
                }
            }
            let _ = collector_ws.finish_and_record();
            stop_c.store(true, Ordering::Relaxed);
        })
        .map_err(|e| format!("spawn live-ws thread: {e}"))?;

    Ok(LiveSessionHandle {
        stop,
        model,
        voice,
        screen_stream_mode: effective_stream_mode,
        screen_telemetry,
        resume_handle: resume_slot,
        mic_worker,
        worker: Some(worker),
    })
}

/// Process-wide manager holding at most one active native Gemini Live voice session.
pub struct LiveSessionManager {
    active: Mutex<Option<LiveSessionHandle>>,
}

impl LiveSessionManager {
    fn new() -> Self {
        Self {
            active: Mutex::new(None),
        }
    }

    pub fn status(&self) -> Value {
        let guard = self.active.lock().ok();
        let active_ref = guard.as_ref().and_then(|g| g.as_ref());
        match active_ref {
            Some(h) if h.is_running() => {
                let st = h.screen_telemetry.snapshot();
                json!({
                    "active": true,
                    "model": h.model(),
                    "voice": h.voice(),
                    "resume_handle_present": h.has_resume_handle(),
                    "input_rate": GEMINI_INPUT_RATE,
                    "output_rate": GEMINI_OUTPUT_RATE,
                    "screen_stream": {
                        "mode": h.screen_stream_mode.as_str(),
                        "frames_sent": st.frames_sent,
                        "frames_skipped_hash": st.frames_skipped_hash,
                        "frames_skipped_idle": st.frames_skipped_idle,
                        "frames_skipped_privacy": st.frames_skipped_privacy,
                        "last_encode_ms": st.last_encode_ms,
                    },
                })
            }
            _ => json!({
                "active": false,
                "input_rate": GEMINI_INPUT_RATE,
                "output_rate": GEMINI_OUTPUT_RATE,
            }),
        }
    }

    pub fn start(&self, api_key: String, cfg: LiveConfig) -> Result<Value, String> {
        self.start_with_events(api_key, cfg, None)
    }

    pub fn start_with_events(
        &self,
        api_key: String,
        cfg: LiveConfig,
        event_tx: Option<mpsc::Sender<LiveEvent>>,
    ) -> Result<Value, String> {
        let keys = if api_key.trim().is_empty() {
            Vec::new()
        } else {
            vec![api_key]
        };
        self.start_with_keys_and_events(keys, cfg, event_tx)
    }

    pub fn start_with_keys_and_events(
        &self,
        api_keys: Vec<String>,
        cfg: LiveConfig,
        event_tx: Option<mpsc::Sender<LiveEvent>>,
    ) -> Result<Value, String> {
        let mut guard = self
            .active
            .lock()
            .map_err(|_| "live session manager lock poisoned".to_string())?;
        if let Some(mut old) = guard.take() {
            old.stop();
        }
        let handle = start_live_session_with_keys(api_keys, cfg, event_tx)?;
        let out = json!({
            "started": true,
            "model": handle.model(),
            "voice": handle.voice(),
        });
        *guard = Some(handle);
        Ok(out)
    }

    pub fn stop(&self) -> Value {
        if let Ok(mut guard) = self.active.lock() {
            if let Some(mut h) = guard.take() {
                h.stop();
                let st = h.screen_telemetry.snapshot();
                return json!({
                    "stopped": true,
                    "screen_stream": {
                        "mode": h.screen_stream_mode.as_str(),
                        "frames_sent": st.frames_sent,
                        "frames_skipped_hash": st.frames_skipped_hash,
                        "frames_skipped_idle": st.frames_skipped_idle,
                        "frames_skipped_privacy": st.frames_skipped_privacy,
                        "last_encode_ms": st.last_encode_ms,
                    }
                });
            }
        }
        json!({"stopped": false})
    }
}

/// Returns the process-wide `LiveSessionManager` used by `pipe.rs` and Tauri in-process calls.
pub fn global_manager() -> &'static LiveSessionManager {
    static MGR: OnceLock<LiveSessionManager> = OnceLock::new();
    MGR.get_or_init(LiveSessionManager::new)
}

