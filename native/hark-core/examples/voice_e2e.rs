//! Automated live-voice E2E harness: streams real Thai PCM16 audio into `gemini-4-live`
//! using HarkOS's production `LiveConfig`, `LiveEventProcessor`, `LoopGuard`, `screen_watch`,
//! and desktop tools with zero human intervention.

use hark_core::audio_io::GEMINI_INPUT_RATE;
use hark_core::live::protocol::{
    build_ambient_context_message, build_audio_chunk_message, build_silent_context_message,
    LiveConfig, GEMINI_LIVE_HOST, GEMINI_LIVE_PORT,
};
use hark_core::live::session::{drive_transport, LiveEvent, LiveEventProcessor, SpeakerSink};
use hark_core::live::ws::connect_tls;
use hark_core::screen_watch::{
    run_watch_loop, ScreenStreamConfig, ScreenStreamMode, WatchStreamContext, DEFAULT_DEBOUNCE,
};
use hark_core::tools::vision_grounding::load_api_keys;
use hark_core::win32_native;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

struct NullSpeaker;
impl SpeakerSink for NullSpeaker {
    fn push_audio(&self, _pcm16_le: Vec<u8>) {}
    fn clear_barge_in(&self) {}
}

fn stream_pcm_file(path: &PathBuf, out_tx: &mpsc::Sender<String>) -> Result<Duration, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    // 100ms chunks at 16kHz mono PCM16 = 3200 bytes.
    let chunk_bytes = (GEMINI_INPUT_RATE as usize / 10) * 2;
    let t0 = Instant::now();
    for chunk in bytes.chunks(chunk_bytes) {
        let msg = build_audio_chunk_message(chunk, GEMINI_INPUT_RATE);
        out_tx.send(msg.to_string()).map_err(|_| "out_tx closed".to_string())?;
        thread::sleep(Duration::from_millis(100));
    }
    // Send ~2.0s of trailing silence so server VAD closes the utterance naturally.
    let silence = vec![0u8; chunk_bytes];
    for _ in 0..20 {
        let msg = build_audio_chunk_message(&silence, GEMINI_INPUT_RATE);
        if out_tx.send(msg.to_string()).is_err() {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(t0.elapsed())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("Usage: cargo run --example voice_e2e -- <pcm_file> [pcm_file...] [--wait-secs N] [--pre-delay-ms N] [--mode smart|live_1fps|off]");
        std::process::exit(2);
    }

    let mut pcm_files: Vec<PathBuf> = Vec::new();
    let mut wait_secs: u64 = 18;
    let mut pre_delay_ms: u64 = 2500;
    let mut mode = ScreenStreamMode::Smart;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--wait-secs" => {
                wait_secs = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(18);
                i += 2;
            }
            "--pre-delay-ms" => {
                pre_delay_ms = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(2500);
                i += 2;
            }
            "--mode" => {
                let raw = args.get(i + 1).map(String::as_str).unwrap_or("smart");
                mode = ScreenStreamMode::parse(raw).expect("valid --mode");
                i += 2;
            }
            other => {
                pcm_files.push(PathBuf::from(other));
                i += 1;
            }
        }
    }

    let keys = load_api_keys();
    if keys.is_empty() {
        eprintln!("ERROR: no Gemini API keys found.");
        std::process::exit(1);
    }
    let active_win = win32_native::active_window().ok().map(|w| w.title).filter(|t| !t.is_empty());
    let cfg = LiveConfig {
        system_instruction: "ตอบเป็นภาษาไทยธรรมชาติ กระชับ ชัดเจน และตรงประเด็น".to_string(),
        active_window: active_win.clone(),
        screen_stream_mode: mode,
        ..LiveConfig::default()
    };
    println!(
        "=== VOICE E2E START model={} mode={} max_w={} active_window={:?} keys={} ===",
        cfg.model,
        mode.as_str(),
        cfg.screen_stream_max_width,
        active_win,
        keys.len()
    );

    let (out_tx, out_rx) = mpsc::channel::<String>();
    let (ev_tx, ev_rx) = mpsc::channel::<LiveEvent>();
    let processor = Arc::new(LiveEventProcessor::new(
        Arc::new(NullSpeaker),
        out_tx.clone(),
        Some(ev_tx),
        cfg.enable_non_blocking,
    ));

    let stop = Arc::new(AtomicBool::new(false));
    let connected = Arc::new(AtomicBool::new(false));
    let turn_done = Arc::new(AtomicBool::new(false));

    // Spawn real DXGI screen_watch stream using production WatchStreamContext.
    let watch_ctx = WatchStreamContext {
        cfg: ScreenStreamConfig::from_settings(
            mode,
            cfg.screen_stream_max_width,
            cfg.screen_stream_cooldown_ms,
        ),
        initial_window: active_win.clone().unwrap_or_default(),
        slot: processor.screen_frame_slot(),
        activity: processor.screen_activity(),
        telemetry: processor.screen_telemetry(),
    };
    let stop_w = Arc::clone(&stop);
    let out_tx_w = out_tx.clone();
    let _watch_handle = thread::spawn(move || {
        run_watch_loop(stop_w, DEFAULT_DEBOUNCE, Some(watch_ctx), |ch| {
            println!("[watch] {}", ch.to_context_line());
            let _ = out_tx_w.send(build_silent_context_message(&ch.to_context_line()).to_string());
        });
    });

    // Event logger thread.
    let conn_c = Arc::clone(&connected);
    let done_c = Arc::clone(&turn_done);
    let in_flight = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let in_flight_ev = Arc::clone(&in_flight);
    let last_event_ms = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let epoch = Instant::now();
    let last_ev_c = Arc::clone(&last_event_ms);
    let _ev_handle = thread::spawn(move || {
        let mut out_buf = String::new();
        while let Ok(ev) = ev_rx.recv() {
            last_ev_c.store(epoch.elapsed().as_millis() as u64, Ordering::Release);
            match ev {
                LiveEvent::Connected { resumed } => {
                    println!("[ev] CONNECTED resumed={resumed}");
                    conn_c.store(true, Ordering::Release);
                }
                LiveEvent::InputTranscript(t) => {
                    println!("[ev] USER: {t}");
                }
                LiveEvent::OutputTranscript(t) | LiveEvent::ModelText(t) => {
                    out_buf.push_str(&t);
                }
                LiveEvent::ToolStarted { id, name } => {
                    in_flight_ev.fetch_add(1, Ordering::AcqRel);
                    done_c.store(false, Ordering::Release);
                    println!("[ev] TOOL_START id={id} name={name}");
                }
                LiveEvent::ToolFinished { id, name, ok, receipt, .. } => {
                    let prev = in_flight_ev.load(Ordering::Acquire);
                    if prev > 0 { in_flight_ev.fetch_sub(1, Ordering::AcqRel); }
                    println!("[ev] TOOL_DONE  id={id} name={name} ok={ok} receipt={receipt:?}");
                }
                LiveEvent::TurnComplete => {
                    if !out_buf.trim().is_empty() {
                        println!("[ev] AI: {}", out_buf.trim());
                        out_buf.clear();
                    }
                    let fl = in_flight_ev.load(Ordering::Acquire);
                    println!("[ev] TURN_COMPLETE (in_flight={fl})");
                    if fl == 0 {
                        done_c.store(true, Ordering::Release);
                    }
                }
                LiveEvent::Interrupted => println!("[ev] INTERRUPTED"),
                LiveEvent::Disconnected { reason } => println!("[ev] DISCONNECTED: {reason}"),
                LiveEvent::GoAway { time_left } => println!("[ev] GO_AWAY: {time_left:?}"),
                _ => {}
            }
        }
    });

    // Connect WebSocket with key failover.
    let mut ws_opt = None;
    for k in &keys {
        let path = hark_core::live::protocol::live_ws_path(k);
        if let Ok(ws) = connect_tls(GEMINI_LIVE_HOST, GEMINI_LIVE_PORT, &path, &[], Duration::from_secs(8)) {
            ws_opt = Some(ws);
            break;
        }
    }
    let mut ws = ws_opt.expect("failed to connect Gemini Live WS with any key");

    let proc_ws = Arc::clone(&processor);
    let stop_ws = Arc::clone(&stop);
    let cfg_ws = cfg.clone();
    let ws_thread = thread::spawn(move || {
        let res = drive_transport(&mut ws, &cfg_ws, &proc_ws, &out_rx, &stop_ws);
        println!("[ws] exited: {res:?}");
    });

    // Wait for SetupComplete (up to 10s).
    let setup_t0 = Instant::now();
    while !connected.load(Ordering::Acquire) && setup_t0.elapsed() < Duration::from_secs(10) {
        thread::sleep(Duration::from_millis(50));
    }
    if !connected.load(Ordering::Acquire) {
        eprintln!("ERROR: timed out waiting for SetupComplete");
        stop.store(true, Ordering::Relaxed);
        let _ = ws_thread.join();
        std::process::exit(1);
    }

    // Give screen_watch a window to observe the initial screen before speaking.
    thread::sleep(Duration::from_millis(pre_delay_ms));
    // Also notify active window once in case user switched before audio began.
    if let Ok(w) = win32_native::active_window() {
        if !w.title.is_empty() && !w.title.to_lowercase().contains("harkos") {
            let _ = out_tx.send(build_ambient_context_message(&w.title).to_string());
        }
    }

    for pcm_path in &pcm_files {
        turn_done.store(false, Ordering::Release);
        processor.screen_activity().note_user_activity();
        let turn_t0 = Instant::now();
        println!("--- SPEAKING: {} ---", pcm_path.file_name().and_then(|n| n.to_str()).unwrap_or("?"));
        if let Err(e) = stream_pcm_file(pcm_path, &out_tx) {
            eprintln!("stream error: {e}");
            break;
        }
        let wait_t0 = Instant::now();
        let mut quiet_since: Option<Instant> = None;
        while wait_t0.elapsed() < Duration::from_secs(wait_secs) {
            let ready = turn_done.load(Ordering::Acquire) && in_flight.load(Ordering::Acquire) == 0;
            if ready {
                let q = quiet_since.get_or_insert_with(Instant::now);
                // Allow brief grace window so chained non-blocking tool calls can fire cleanly.
                if q.elapsed() >= Duration::from_millis(1200) {
                    break;
                }
            } else {
                quiet_since = None;
            }
            let msg = build_audio_chunk_message(&vec![0u8; 3200], GEMINI_INPUT_RATE);
            let _ = out_tx.send(msg.to_string());
            thread::sleep(Duration::from_millis(100));
        }
        let snap = processor.screen_telemetry().snapshot();
        println!(
            "[telemetry] turn_ms={} sent={} skip_hash={} skip_idle={} skip_privacy={} last_encode_ms={}",
            turn_t0.elapsed().as_millis(),
            snap.frames_sent,
            snap.frames_skipped_hash,
            snap.frames_skipped_idle,
            snap.frames_skipped_privacy,
            snap.last_encode_ms
        );
    }

    stop.store(true, Ordering::Relaxed);
    let _ = ws_thread.join();
    let snap = processor.screen_telemetry().snapshot();
    println!(
        "=== VOICE E2E DONE sent={} skip_hash={} skip_idle={} skip_privacy={} last_encode_ms={} ===",
        snap.frames_sent,
        snap.frames_skipped_hash,
        snap.frames_skipped_idle,
        snap.frames_skipped_privacy,
        snap.last_encode_ms
    );
}
