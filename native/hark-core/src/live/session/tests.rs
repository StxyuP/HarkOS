use super::*;
use crate::audio::base64_from_bytes;
use std::io::Cursor;

struct MockSpeaker {
    chunks: Mutex<Vec<Vec<u8>>>,
    clears: Mutex<usize>,
}

impl MockSpeaker {
    fn new() -> Self {
        Self {
            chunks: Mutex::new(Vec::new()),
            clears: Mutex::new(0),
        }
    }
}

impl SpeakerSink for MockSpeaker {
    fn push_audio(&self, pcm16_le: Vec<u8>) {
        self.chunks.lock().unwrap().push(pcm16_le);
    }
    fn clear_barge_in(&self) {
        *self.clears.lock().unwrap() += 1;
    }
}

struct DuplexMem {
    rx: Cursor<Vec<u8>>,
    tx: Vec<u8>,
}

impl Read for DuplexMem {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.rx.read(buf)
    }
}

impl Write for DuplexMem {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.tx.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn server_text_frame(text: &str) -> Vec<u8> {
    let payload = text.as_bytes();
    let mut f = vec![0x81];
    if payload.len() < 126 {
        f.push(payload.len() as u8);
    } else {
        f.push(126);
        f.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    }
    f.extend_from_slice(payload);
    f
}

#[test]
fn session_processor_handles_barge_in_blocking_tool_and_cancellation() {
    let speaker = Arc::new(MockSpeaker::new());
    let (out_tx, out_rx) = mpsc::channel();
    let (ev_tx, ev_rx) = mpsc::channel();
    let proc = LiveEventProcessor::new(Arc::clone(&speaker), out_tx, Some(ev_tx), true);

    // 1. Audio arrives -> speaker plays; Interrupted -> speaker clears immediately.
    proc.handle_event(ServerEvent::AudioChunk {
        pcm16_le: vec![10, 20, 30, 40],
        mime_type: "audio/pcm;rate=24000".to_string(),
    });
    assert_eq!(speaker.chunks.lock().unwrap().len(), 1);
    proc.handle_event(ServerEvent::Interrupted);
    assert_eq!(*speaker.clears.lock().unwrap(), 1);

    // 2. Fast blocking tool (`screen` action=time) executes off-thread in FIFO order and sends toolResponse.
    proc.handle_event(ServerEvent::ToolCall(vec![IncomingToolCall {
        id: "call-time-1".to_string(),
        name: "screen".to_string(),
        args: json!({"action": "time"}),
    }]));
    let sent = out_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("toolResponse frame");
    let parsed: Value = serde_json::from_str(&sent).expect("valid json");
    assert_eq!(parsed["toolResponse"]["functionResponses"][0]["id"], "call-time-1");
    assert_eq!(
        parsed["toolResponse"]["functionResponses"][0]["response"]["status"],
        "ok"
    );

    // 3. Cancelled tool id is dropped before execution.
    proc.handle_event(ServerEvent::ToolCallCancellation(vec![
        "call-cancelled".to_string(),
    ]));
    proc.handle_event(ServerEvent::ToolCall(vec![IncomingToolCall {
        id: "call-cancelled".to_string(),
        name: "screen".to_string(),
        args: json!({"action": "time"}),
    }]));
    assert!(
        out_rx.recv_timeout(Duration::from_millis(120)).is_err(),
        "cancelled call must not emit toolResponse"
    );

    // 4. Resumption handle + GoAway triggers reconnect signal (`true`).
    proc.handle_event(ServerEvent::SessionResumptionUpdate {
        handle: "resume-xyz".to_string(),
        resumable: true,
    });
    assert_eq!(proc.latest_resume_handle().as_deref(), Some("resume-xyz"));
    assert!(proc.handle_event(ServerEvent::GoAway {
        time_left: Some("10s".to_string()),
    }));

    let events: Vec<LiveEvent> = ev_rx.try_iter().collect();
    assert!(events.contains(&LiveEvent::Interrupted));
    assert!(events.contains(&LiveEvent::ResumptionHandle("resume-xyz".to_string())));
}

#[test]
fn drive_transport_sends_setup_plays_audio_and_requests_reconnect_on_go_away() {
    let audio_b64 = base64_from_bytes(&[1, 0, 2, 0]);
    let mut wire = Vec::new();
    wire.extend(server_text_frame(&json!({"setupComplete": {}}).to_string()));
    wire.extend(server_text_frame(
        &json!({
            "serverContent": {
                "modelTurn": {
                    "parts": [{"inlineData": {"mimeType": "audio/pcm;rate=24000", "data": audio_b64}}]
                }
            }
        })
        .to_string(),
    ));
    wire.extend(server_text_frame(
        &json!({"goAway": {"timeLeft": "5s"}}).to_string(),
    ));

    let mut ws = WsTransport::new(DuplexMem {
        rx: Cursor::new(wire),
        tx: Vec::new(),
    });
    let speaker = Arc::new(MockSpeaker::new());
    let (out_tx, out_rx) = mpsc::channel();
    let proc = LiveEventProcessor::new(Arc::clone(&speaker), out_tx, None, true);
    let stop = AtomicBool::new(false);

    let reconnect =
        drive_transport(&mut ws, &LiveConfig::default(), &proc, &out_rx, &stop).expect("drive");
    assert!(reconnect, "GoAway must request graceful reconnect");
    assert_eq!(speaker.chunks.lock().unwrap().as_slice(), &[vec![1, 0, 2, 0]]);
}

fn server_binary_frame(payload: &[u8]) -> Vec<u8> {
    let mut frame = vec![0x82];
    if payload.len() < 126 {
        frame.push(payload.len() as u8);
    } else {
        frame.push(126);
        frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    }
    frame.extend_from_slice(payload);
    frame
}

#[test]
fn drive_transport_decodes_binary_json_setup_and_audio_frames() {
    let audio_b64 = base64_from_bytes(&[9, 0, 8, 0]);
    let mut wire = Vec::new();
    wire.extend(server_binary_frame(json!({"setupComplete": {}}).to_string().as_bytes()));
    wire.extend(server_binary_frame(
        json!({
            "serverContent": {
                "outputTranscription": { "text": "สวัสดีครับ" },
                "modelTurn": {
                    "parts": [{"inlineData": {"mimeType": "audio/pcm;rate=24000", "data": audio_b64}}]
                }
            }
        })
        .to_string()
        .as_bytes(),
    ));
    wire.extend(server_binary_frame(
        json!({"goAway": {"timeLeft": "3s"}}).to_string().as_bytes(),
    ));

    let mut ws = WsTransport::new(DuplexMem {
        rx: Cursor::new(wire),
        tx: Vec::new(),
    });
    let speaker = Arc::new(MockSpeaker::new());
    let (out_tx, out_rx) = mpsc::channel();
    let (ev_tx, ev_rx) = mpsc::channel();
    let proc = LiveEventProcessor::new(Arc::clone(&speaker), out_tx, Some(ev_tx), true);
    let stop = AtomicBool::new(false);

    let reconnect =
        drive_transport(&mut ws, &LiveConfig::default(), &proc, &out_rx, &stop).expect("drive");
    assert!(reconnect, "Binary GoAway frame must request reconnect");
    assert_eq!(speaker.chunks.lock().unwrap().as_slice(), &[vec![9, 0, 8, 0]]);
    let events: Vec<LiveEvent> = ev_rx.try_iter().collect();
    assert!(events.contains(&LiveEvent::Connected { resumed: false }));
    assert!(events.contains(&LiveEvent::OutputTranscript("สวัสดีครับ".to_string())));
}

#[test]
fn drive_transport_drains_passive_screen_frame_after_audio_and_tracks_activity() {
    struct SharedTxDuplex {
        rx: Cursor<Vec<u8>>,
        tx: Arc<Mutex<Vec<u8>>>,
    }
    impl Read for SharedTxDuplex {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.rx.read(buf)
        }
    }
    impl Write for SharedTxDuplex {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.tx.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut wire = Vec::new();
    wire.extend(server_text_frame(&json!({"setupComplete": {}}).to_string()));
    wire.extend(server_text_frame(
        &json!({"serverContent": {"inputTranscription": {"text": "หน้าจอนี้คืออะไร"}}}).to_string(),
    ));
    wire.extend(server_text_frame(
        &json!({"goAway": {"timeLeft": "1s"}}).to_string(),
    ));

    let tx_buf = Arc::new(Mutex::new(Vec::new()));
    let mut ws = WsTransport::new(SharedTxDuplex {
        rx: Cursor::new(wire),
        tx: Arc::clone(&tx_buf),
    });
    let speaker = Arc::new(MockSpeaker::new());
    let (out_tx, out_rx) = mpsc::channel();
    let proc = LiveEventProcessor::new(Arc::clone(&speaker), out_tx, None, true);
    proc.screen_frame_slot().publish(crate::screen_watch::PendingScreenFrame {
        jpeg: vec![0xFF, 0xD8, 0xFF, 0xD9],
        context_line: "[Passive screen frame: 20% center in 'Brave']".to_string(),
        frame_hash: 42,
    });
    let stop = AtomicBool::new(false);

    let reconnect =
        drive_transport(&mut ws, &LiveConfig::default(), &proc, &out_rx, &stop).expect("drive");
    assert!(reconnect);
    assert!(proc.screen_activity().is_user_active(Duration::from_secs(5)));
    assert!(proc.screen_frame_slot().take().is_none(), "pending frame must be drained");
    assert_eq!(proc.screen_telemetry().snapshot().frames_sent, 1);

    let raw_out = tx_buf.lock().unwrap().clone();
    // Client frames are masked (RFC 6455); unmask each frame payload to inspect JSON.
    let mut pos = 0;
    let mut texts = String::new();
    while pos + 2 <= raw_out.len() {
        let len7 = (raw_out[pos + 1] & 0x7F) as usize;
        let (plen, hdr_end) = if len7 < 126 {
            (len7, pos + 2)
        } else if len7 == 126 {
            (u16::from_be_bytes([raw_out[pos + 2], raw_out[pos + 3]]) as usize, pos + 4)
        } else {
            break;
        };
        let mask = &raw_out[hdr_end..hdr_end + 4];
        let payload: Vec<u8> = raw_out[hdr_end + 4..hdr_end + 4 + plen]
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ mask[i % 4])
            .collect();
        texts.push_str(&String::from_utf8_lossy(&payload));
        texts.push('\n');
        pos = hdr_end + 4 + plen;
    }
    assert!(texts.contains("Passive screen frame"), "context note must be sent: {texts}");
    assert!(texts.contains("\"video\""), "video frame must be sent: {texts}");
}

#[test]
fn session_processor_dedups_repeated_call_and_aborts_dependent_batch_on_stateful_error() {
    let speaker = Arc::new(MockSpeaker::new());
    let (out_tx, out_rx) = mpsc::channel();
    let proc = LiveEventProcessor::new(Arc::clone(&speaker), out_tx, None, false);

    // 1. Exact duplicate call in the same turn is short-circuited by LoopGuard.
    proc.handle_event(ServerEvent::ToolCall(vec![IncomingToolCall {
        id: "dup-1".to_string(),
        name: "screen".to_string(),
        args: json!({"action": "time"}),
    }]));
    let first: Value = serde_json::from_str(&out_rx.recv_timeout(Duration::from_secs(2)).unwrap()).unwrap();
    assert_eq!(first["toolResponse"]["functionResponses"][0]["response"]["status"], "ok");

    proc.handle_event(ServerEvent::ToolCall(vec![IncomingToolCall {
        id: "dup-2".to_string(),
        name: "screen".to_string(),
        args: json!({"action": "time"}),
    }]));
    let second: Value = serde_json::from_str(&out_rx.recv_timeout(Duration::from_secs(2)).unwrap()).unwrap();
    assert_eq!(
        second["toolResponse"]["functionResponses"][0]["response"]["duplicate_call"],
        true
    );
    assert_eq!(
        second["toolResponse"]["functionResponses"][0]["response"]["stop_loop"],
        true
    );

    // 2. TurnComplete resets LoopGuard; a failing stateful batch aborts step 2 cleanly.
    proc.handle_event(ServerEvent::TurnComplete);
    proc.handle_event(ServerEvent::ToolCall(vec![
        IncomingToolCall {
            id: "batch-1".to_string(),
            name: "act".to_string(),
            args: json!({"action": "type"}), // invalid_arg: missing text
        },
        IncomingToolCall {
            id: "batch-2".to_string(),
            name: "act".to_string(),
            args: json!({"action": "hotkey", "keys": "ctrl+s"}),
        },
    ]));
    let r1: Value = serde_json::from_str(&out_rx.recv_timeout(Duration::from_secs(2)).unwrap()).unwrap();
    let r2: Value = serde_json::from_str(&out_rx.recv_timeout(Duration::from_secs(2)).unwrap()).unwrap();
    assert_eq!(r1["toolResponse"]["functionResponses"][0]["id"], "batch-1");
    assert!(r1["toolResponse"]["functionResponses"][0]["response"]["recovery_hint"].is_string());
    assert_eq!(r2["toolResponse"]["functionResponses"][0]["id"], "batch-2");
    assert_eq!(r2["toolResponse"]["functionResponses"][0]["response"]["skipped"], true);
}

#[test]
fn zero_pcm_glitch_filter_drops_tiny_silence_and_keeps_real_audio() {
    assert!(is_zero_pcm_glitch(&[]));
    assert!(is_zero_pcm_glitch(&[0, 0]));
    assert!(is_zero_pcm_glitch(&[0, 0, 0, 0]));
    assert!(!is_zero_pcm_glitch(&[0, 1]));
    assert!(!is_zero_pcm_glitch(&[0, 0, 0, 0, 0, 0]));

    let speaker = Arc::new(MockSpeaker::new());
    let (out_tx, _out_rx) = mpsc::channel::<String>();
    let proc = LiveEventProcessor::new(Arc::clone(&speaker), out_tx, None, false);
    proc.handle_event(ServerEvent::AudioChunk {
        pcm16_le: vec![0, 0, 0, 0],
        mime_type: "audio/pcm;rate=24000".to_string(),
    });
    proc.handle_event(ServerEvent::AudioChunk {
        pcm16_le: vec![10, 20, 30, 40],
        mime_type: "audio/pcm;rate=24000".to_string(),
    });
    assert_eq!(speaker.chunks.lock().unwrap().len(), 1);
    assert_eq!(speaker.chunks.lock().unwrap()[0], vec![10, 20, 30, 40]);
}

#[test]
fn echo_gate_attenuates_bleed_and_preserves_speech_and_hangover() {
    let soft: Vec<u8> = [800i16; 16].iter().flat_map(|s| s.to_le_bytes()).collect();
    let loud: Vec<u8> = [2000i16; 16].iter().flat_map(|s| s.to_le_bytes()).collect();

    assert_eq!(manager::gate_mic_echo(soft.clone(), false), soft);

    let attenuated = manager::gate_mic_echo(soft.clone(), true);
    let att_rms = manager::pcm16_rms(&attenuated);
    assert!(att_rms > 0 && att_rms < manager::pcm16_rms(&soft));

    let mut gate = manager::EchoGate::new(1400);
    let (passed, trig) = gate.filter(loud.clone(), true);
    assert_eq!(passed, loud);
    assert_eq!(trig, Some(2000));

    // Trailing soft chunk immediately after speech stays unattenuated via hangover.
    let (tail, trig_tail) = gate.filter(soft.clone(), true);
    assert_eq!(tail, soft);
    assert_eq!(trig_tail, None);
}

#[test]
fn echo_gate_adapts_to_quiet_room_and_triggers_local_clear_on_sustained_speech() {
    let quiet_idle: Vec<u8> = [100i16; 16].iter().flat_map(|s| s.to_le_bytes()).collect();
    let soft_speech: Vec<u8> = [850i16; 16].iter().flat_map(|s| s.to_le_bytes()).collect();
    let mut gate = manager::EchoGate::new(1400);

    // Warm up noise floor with 12 quiet idle chunks -> effective threshold drops to 700.
    for _ in 0..12 {
        let d = gate.filter_decision(quiet_idle.clone(), false);
        assert!(!d.local_barge_in_clear);
    }
    assert_eq!(gate.effective_threshold(), 700);

    // 1st speech chunk passes untouched but waits for 2nd chunk before local speaker clear.
    let d1 = gate.filter_decision(soft_speech.clone(), true);
    assert_eq!(d1.pcm, soft_speech);
    assert!(!d1.local_barge_in_clear);

    // 2nd consecutive speech chunk (~80 ms) fires local_barge_in_clear immediately.
    let d2 = gate.filter_decision(soft_speech.clone(), true);
    assert_eq!(d2.pcm, soft_speech);
    assert!(d2.local_barge_in_clear);
}

#[test]
fn voice_quick_command_filter_blocks_ambiguous_english_and_allows_clear_commands() {
    type P = LiveEventProcessor<MockSpeaker>;
    assert!(!P::is_safe_voice_quick_command("dark"));
    assert!(!P::is_safe_voice_quick_command("left"));
    assert!(!P::is_safe_voice_quick_command("play"));
    assert!(!P::is_safe_voice_quick_command("next"));
    assert!(!P::is_safe_voice_quick_command("lock"));
    assert!(P::is_safe_voice_quick_command("mute"));
    assert!(P::is_safe_voice_quick_command("screenshot"));
    assert!(P::is_safe_voice_quick_command("volume up"));
    assert!(P::is_safe_voice_quick_command("เพิ่มเสียง"));
    assert!(P::is_safe_voice_quick_command("ปิดเสียง"));
}

#[test]
fn attach_recovery_hint_adds_actionable_guidance_without_overwriting() {
    let mut refused = json!({"error": "blocked: secret path", "refused": true});
    attach_recovery_hint("files", &json!({"action": "read"}), &mut refused);
    assert!(refused["recovery_hint"].as_str().unwrap().contains("Do not retry"));

    let mut stale_ref = json!({"error": "ref 7 not found in snapshot"});
    attach_recovery_hint("browser", &json!({"action": "click", "ref": 7}), &mut stale_ref);
    assert!(stale_ref["recovery_hint"].as_str().unwrap().contains("snapshot"));

    let mut missing_file = json!({"error": "No such file or directory"});
    attach_recovery_hint("files", &json!({"action": "read", "path": "foo.txt"}), &mut missing_file);
    assert!(missing_file["recovery_hint"].as_str().unwrap().contains("files(action='find'"));

    let mut preserved = json!({"error": "custom", "hint": "already set"});
    attach_recovery_hint("files", &json!({"action": "read"}), &mut preserved);
    assert!(preserved.get("recovery_hint").is_none());
}

#[test]
fn turn_complete_does_not_reset_loop_guard_while_tools_in_flight() {
    let speaker = Arc::new(MockSpeaker::new());
    let (out_tx, _out_rx) = mpsc::channel::<String>();
    let proc = LiveEventProcessor::new(Arc::clone(&speaker), out_tx, None, true);

    // Record one completed `look` in the current turn.
    let mut look_out = json!({"status": "ok"});
    match proc.loop_guard.check_before_call("look", &json!({"question": "a"})) {
        super::super::loop_guard::GuardDecision::Allow { remaining_budget } => {
            proc.loop_guard.record_outcome("look", &json!({"question": "a"}), &mut look_out, true, remaining_budget);
        }
        other => panic!("expected Allow, got {other:?}"),
    }

    // While a tool batch is in flight, intermediate TurnComplete must preserve loop budget.
    {
        let _guard = InFlightToolGuard::enter(Arc::clone(&proc.in_flight_tools));
        proc.handle_event(ServerEvent::TurnComplete);
        proc.handle_event(ServerEvent::InputTranscript("continue".to_string()));
        match proc.loop_guard.check_before_call("look", &json!({"question": "b"})) {
            super::super::loop_guard::GuardDecision::ShortCircuit { reason, .. } => {
                assert_eq!(reason, "duplicate_look");
            }
            other => panic!("expected duplicate_look while in-flight, got {other:?}"),
        }
    }

    // Once all tools settle (in_flight == 0), TurnComplete resets cleanly.
    assert_eq!(proc.in_flight_tools.load(Ordering::Acquire), 0);
    proc.handle_event(ServerEvent::TurnComplete);
    assert!(matches!(
        proc.loop_guard.check_before_call("look", &json!({"question": "c"})),
        super::super::loop_guard::GuardDecision::Allow { .. }
    ));
}

#[test]
fn synth_tool_earcon_is_40ms_soft_and_fades_out() {
    let pcm = synth_tool_earcon_pcm16();
    assert_eq!(pcm.len(), (GEMINI_OUTPUT_RATE as usize * 40 / 1000) * 2);
    let samples: Vec<i16> = pcm
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect();
    let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
    assert!(peak > 500 && peak <= 3_000, "unexpected earcon peak {peak}");
    assert!(samples.last().copied().unwrap_or(999).abs() < 50);
}

#[test]
fn drive_transport_triggers_ping_and_exits_on_silent_socket() {
    struct SilentStream {
        tx: Arc<Mutex<Vec<u8>>>,
    }
    impl Read for SilentStream {
        fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
            thread::sleep(Duration::from_millis(5));
            Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "silent"))
        }
    }
    impl Write for SilentStream {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.tx.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let tx_log = Arc::new(Mutex::new(Vec::<u8>::new()));
    let mut ws = WsTransport::new(SilentStream {
        tx: Arc::clone(&tx_log),
    });
    let speaker = Arc::new(MockSpeaker::new());
    let (out_tx, out_rx) = mpsc::channel();
    let proc = LiveEventProcessor::new(speaker, out_tx, None, true);
    let stop = AtomicBool::new(false);

    let err = drive_transport_with_keepalive(
        &mut ws,
        &LiveConfig::default(),
        &proc,
        &out_rx,
        &stop,
        KeepaliveConfig {
            ping_interval: Duration::from_millis(20),
            pong_timeout: Duration::from_millis(25),
        },
    )
    .expect_err("silent socket must trigger keepalive timeout");
    assert!(err.contains("keepalive pong timeout"), "unexpected err: {err}");

    // Verify wire bytes include a client Ping frame header (0x89, 0x82).
    let wire = tx_log.lock().unwrap();
    assert!(
        wire.windows(2).any(|w| w == [0x89, 0x82]),
        "expected masked Ping frame (0x89, 0x82) on wire"
    );
}

#[test]
fn drive_transport_pong_resets_keepalive_watchdog() {
    struct PongThenGoAwayStream {
        step: usize,
        pong_frame: Vec<u8>,
        go_away_frame: Vec<u8>,
        offset: usize,
    }
    impl Read for PongThenGoAwayStream {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            match self.step {
                0..=2 => {
                    self.step += 1;
                    thread::sleep(Duration::from_millis(12));
                    Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "idle"))
                }
                3 => {
                    let rem = self.pong_frame.len() - self.offset;
                    let n = rem.min(buf.len());
                    buf[..n].copy_from_slice(&self.pong_frame[self.offset..self.offset + n]);
                    self.offset += n;
                    if self.offset >= self.pong_frame.len() {
                        self.step = 4;
                        self.offset = 0;
                    }
                    Ok(n)
                }
                4..=5 => {
                    self.step += 1;
                    thread::sleep(Duration::from_millis(10));
                    Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "idle2"))
                }
                _ => {
                    let rem = self.go_away_frame.len() - self.offset;
                    let n = rem.min(buf.len());
                    buf[..n].copy_from_slice(&self.go_away_frame[self.offset..self.offset + n]);
                    self.offset += n;
                    Ok(n)
                }
            }
        }
    }
    impl Write for PongThenGoAwayStream {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut ws = WsTransport::new(PongThenGoAwayStream {
        step: 0,
        pong_frame: vec![0x8A, 0x02, b'h', b'k'],
        go_away_frame: server_text_frame(&json!({"goAway": {"timeLeft": "5s"}}).to_string()),
        offset: 0,
    });
    let speaker = Arc::new(MockSpeaker::new());
    let (out_tx, out_rx) = mpsc::channel();
    let proc = LiveEventProcessor::new(speaker, out_tx, None, true);
    let stop = AtomicBool::new(false);

    let reconnect = drive_transport_with_keepalive(
        &mut ws,
        &LiveConfig::default(),
        &proc,
        &out_rx,
        &stop,
        KeepaliveConfig {
            ping_interval: Duration::from_millis(25),
            pong_timeout: Duration::from_millis(40),
        },
    )
    .expect("pong must reset watchdog and reach GoAway cleanly");
    assert!(reconnect);
}

#[test]
fn reconnect_policy_preserves_handle_on_mid_session_drop_and_retries_before_clearing() {
    use super::manager::{decide_reconnect, ReconnectAction};

    let mut retries = 0u8;
    let mut failures = 0usize;

    // 1. Mid-session network drop (setup_ready = true) MUST keep resume_handle.
    assert_eq!(
        decide_reconnect(
            &TransportExit::Error {
                setup_ready: true,
                reason: "ws keepalive pong timeout".to_string(),
            },
            false,
            true,
            &mut retries,
            &mut failures,
            1,
        ),
        ReconnectAction::ReconnectKeepHandle { backoff_ms: 300 }
    );
    assert_eq!(retries, 0);

    // 2. Pre-setup refusal (e.g. 1011 teardown race) retries twice with backoff before clearing stale handle.
    let pre_err = TransportExit::Error {
        setup_ready: false,
        reason: "ws closed (1011)".to_string(),
    };
    assert_eq!(
        decide_reconnect(&pre_err, false, true, &mut retries, &mut failures, 1),
        ReconnectAction::ReconnectKeepHandle { backoff_ms: 400 }
    );
    assert_eq!(
        decide_reconnect(&pre_err, false, true, &mut retries, &mut failures, 1),
        ReconnectAction::ReconnectKeepHandle { backoff_ms: 1000 }
    );
    assert_eq!(
        decide_reconnect(&pre_err, false, true, &mut retries, &mut failures, 1),
        ReconnectAction::ClearHandleAndReconnect { backoff_ms: 250 }
    );
    assert_eq!(retries, 0);

    // 3. GoAway reconnects immediately while keeping handle.
    assert_eq!(
        decide_reconnect(&TransportExit::GoAway, false, true, &mut retries, &mut failures, 1),
        ReconnectAction::ReconnectKeepHandle { backoff_ms: 0 }
    );
}

fn decode_masked_client_text_frames(wire: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 2 <= wire.len() {
        let opcode = wire[i] & 0x0F;
        let masked = (wire[i + 1] & 0x80) != 0;
        let len7 = (wire[i + 1] & 0x7F) as usize;
        i += 2;
        let len = if len7 < 126 {
            len7
        } else if len7 == 126 {
            let v = u16::from_be_bytes([wire[i], wire[i + 1]]) as usize;
            i += 2;
            v
        } else {
            let v = u64::from_be_bytes(wire[i..i + 8].try_into().unwrap()) as usize;
            i += 8;
            v
        };
        let mask = if masked {
            let m = [wire[i], wire[i + 1], wire[i + 2], wire[i + 3]];
            i += 4;
            Some(m)
        } else {
            None
        };
        let mut payload = wire[i..i + len].to_vec();
        i += len;
        if let Some(m) = mask {
            for (idx, b) in payload.iter_mut().enumerate() {
                *b ^= m[idx & 3];
            }
        }
        if opcode == 0x1 {
            if let Ok(s) = String::from_utf8(payload) {
                out.push(s);
            }
        }
    }
    out
}

#[test]
fn drive_transport_buffers_tool_response_before_setup_and_drops_mic_audio() {
    let mut wire = Vec::new();
    wire.extend(server_text_frame(&json!({"setupComplete": {}}).to_string()));
    wire.extend(server_text_frame(&json!({"goAway": {"timeLeft": "5s"}}).to_string()));

    let tx_log = Arc::new(Mutex::new(Vec::<u8>::new()));
    struct CaptureStream {
        rx: Cursor<Vec<u8>>,
        tx: Arc<Mutex<Vec<u8>>>,
    }
    impl Read for CaptureStream {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.rx.read(buf)
        }
    }
    impl Write for CaptureStream {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.tx.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut ws = WsTransport::new(CaptureStream {
        rx: Cursor::new(wire),
        tx: Arc::clone(&tx_log),
    });
    let speaker = Arc::new(MockSpeaker::new());
    let (out_tx, out_rx) = mpsc::channel();
    // Enqueue a mic audio frame AND a completed toolResponse before SetupComplete arrives.
    out_tx
        .send(build_audio_chunk_message(&[1, 2, 3, 4], GEMINI_INPUT_RATE).to_string())
        .unwrap();
    out_tx
        .send(
            build_tool_response_message(&[ToolCallResult {
                id: "call-reconnect-1".to_string(),
                name: "files".to_string(),
                output: json!({"status": "ok"}),
                scheduling: None,
            }])
            .to_string(),
        )
        .unwrap();

    let proc = LiveEventProcessor::new(speaker, out_tx, None, true);
    let stop = AtomicBool::new(false);
    let reconnect =
        drive_transport(&mut ws, &LiveConfig::default(), &proc, &out_rx, &stop).expect("drive");
    assert!(reconnect);

    let frames = decode_masked_client_text_frames(&tx_log.lock().unwrap());
    assert!(frames.len() >= 2, "expected setup + buffered toolResponse, got {frames:?}");
    assert!(frames[0].contains("\"setup\""), "first frame must be setup");
    assert!(
        frames.iter().any(|f| f.contains("call-reconnect-1")),
        "toolResponse queued during reconnect must be flushed after SetupComplete"
    );
    assert!(
        !frames.iter().any(|f| f.contains("\"realtimeInput\"")),
        "pre-setup mic realtimeInput must be discarded"
    );
}

#[test]
fn cancelled_set_prunes_on_idle_turn_complete_but_preserves_while_in_flight() {
    let speaker = Arc::new(MockSpeaker::new());
    let (out_tx, _out_rx) = mpsc::channel();
    let proc = LiveEventProcessor::new(speaker, out_tx, None, true);

    proc.handle_event(ServerEvent::ToolCallCancellation(vec![
        "stale-call-1".to_string(),
        "stale-call-2".to_string(),
    ]));
    assert_eq!(proc.cancelled.lock().unwrap().len(), 2);

    // While a tool is in flight, TurnComplete must NOT wipe pending cancel IDs.
    {
        let _guard = InFlightToolGuard::enter(Arc::clone(&proc.in_flight_tools));
        proc.handle_event(ServerEvent::TurnComplete);
        assert_eq!(proc.cancelled.lock().unwrap().len(), 2);
    }

    // Once idle (in_flight == 0), TurnComplete prunes stale cancel IDs cleanly.
    proc.handle_event(ServerEvent::TurnComplete);
    assert!(proc.cancelled.lock().unwrap().is_empty());
}
