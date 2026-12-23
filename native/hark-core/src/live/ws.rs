//! Minimal RFC6455 WebSocket client over `native-tls` (zero extra crates).

use crate::audio::base64_from_bytes;
use native_tls::{TlsConnector, TlsStream};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_MESSAGE_BYTES: usize = 8 * 1024 * 1024;

/// Decoded WebSocket message returned by `WsTransport::recv_message`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WsMessage {
    Text(String),
    Binary(Vec<u8>),
    Pong(Vec<u8>),
    Close,
    /// Non-fatal read timeout while idle between frames; caller should flush outbound queue and retry.
    WouldBlock,
}

/// Computes SHA-1 digest (20 bytes) per FIPS 180-4 for RFC6455 `Sec-WebSocket-Accept`.
pub fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x67452301;
    let mut h1: u32 = 0xEFCDAB89;
    let mut h2: u32 = 0x98BADCFE;
    let mut h3: u32 = 0x10325476;
    let mut h4: u32 = 0xC3D2E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

/// Computes the expected `Sec-WebSocket-Accept` header value for a client key.
pub fn websocket_accept_key(client_key: &str) -> String {
    let mut input = Vec::with_capacity(client_key.len() + WS_GUID.len());
    input.extend_from_slice(client_key.trim().as_bytes());
    input.extend_from_slice(WS_GUID.as_bytes());
    base64_from_bytes(&sha1_digest(&input))
}

fn pseudo_random_bytes<const N: usize>(seed_extra: u64) -> [u8; N] {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15);
    let mut state = nanos ^ seed_extra ^ ((std::process::id() as u64) << 32);
    let mut out = [0u8; N];
    for b in &mut out {
        // SplitMix64 step — sufficient for RFC6455 client masking / nonce.
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        *b = (z ^ (z >> 31)) as u8;
    }
    out
}

/// Generic RFC6455 client framing over any `Read + Write` stream (TLS in prod, Cursor in tests).
pub struct WsTransport<S> {
    stream: S,
    mask_counter: u64,
}

impl<S: Read + Write> WsTransport<S> {
    pub fn new(stream: S) -> Self {
        Self {
            stream,
            mask_counter: 1,
        }
    }

    /// Sends one masked client frame (`opcode`: 1=text, 2=binary, 8=close, 10=pong).
    pub fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), String> {
        self.mask_counter = self.mask_counter.wrapping_add(1);
        let mask = pseudo_random_bytes::<4>(self.mask_counter);
        let len = payload.len();

        let mut header = Vec::with_capacity(14);
        header.push(0x80 | (opcode & 0x0F));
        if len < 126 {
            header.push(0x80 | (len as u8));
        } else if len <= 0xFFFF {
            header.push(0x80 | 126);
            header.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            header.push(0x80 | 127);
            header.extend_from_slice(&(len as u64).to_be_bytes());
        }
        header.extend_from_slice(&mask);

        self.stream
            .write_all(&header)
            .map_err(|e| format!("ws write header: {e}"))?;

        let mut masked = vec![0u8; len];
        for (i, &b) in payload.iter().enumerate() {
            masked[i] = b ^ mask[i & 3];
        }
        self.stream
            .write_all(&masked)
            .map_err(|e| format!("ws write payload: {e}"))?;
        self.stream.flush().map_err(|e| format!("ws flush: {e}"))
    }

    pub fn send_text(&mut self, text: &str) -> Result<(), String> {
        self.send_frame(0x1, text.as_bytes())
    }

    /// Sends a masked RFC6455 client Ping frame (opcode `0x9`) for silent-drop detection.
    pub fn send_ping(&mut self, payload: &[u8]) -> Result<(), String> {
        self.send_frame(0x9, payload)
    }

    pub fn send_close(&mut self) -> Result<(), String> {
        self.send_frame(0x8, &1000u16.to_be_bytes())
    }

    /// Reads `buf.len()` bytes once a frame has started, retrying short 40ms socket timeouts up to 8s.
    fn read_exact_frame_bytes(&mut self, buf: &mut [u8], label: &str) -> Result<(), String> {
        let mut off = 0usize;
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        while off < buf.len() {
            match self.stream.read(&mut buf[off..]) {
                Ok(0) => {
                    return Err(format!("{label}: unexpected EOF"));
                }
                Ok(n) => {
                    off += n;
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock
                            | std::io::ErrorKind::TimedOut
                            | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    if std::time::Instant::now() >= deadline {
                        return Err(format!("{label}: timed out mid-frame after 8s"));
                    }
                    continue;
                }
                Err(e) => return Err(format!("{label}: {e}")),
            }
        }
        Ok(())
    }

    /// Reads the next complete WebSocket message, reassembling fragments and auto-replying to Pings.
    pub fn recv_message(&mut self) -> Result<Option<WsMessage>, String> {
        let mut msg_opcode: Option<u8> = None;
        let mut assembled = Vec::new();

        loop {
            let mut hdr = [0u8; 2];
            match self.stream.read(&mut hdr[..1]) {
                Ok(0) => return Ok(None),
                Ok(1) => {}
                Ok(_) => unreachable!(),
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
                Err(e)
                    if assembled.is_empty()
                        && matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) =>
                {
                    return Ok(Some(WsMessage::WouldBlock));
                }
                Err(e) => return Err(format!("ws read header: {e}")),
            }
            self.read_exact_frame_bytes(&mut hdr[1..2], "ws read header2")?;

            let fin = (hdr[0] & 0x80) != 0;
            let opcode = hdr[0] & 0x0F;
            let masked = (hdr[1] & 0x80) != 0;
            let len7 = hdr[1] & 0x7F;

            let payload_len: usize = if len7 < 126 {
                len7 as usize
            } else if len7 == 126 {
                let mut ext = [0u8; 2];
                self.read_exact_frame_bytes(&mut ext, "ws read len16")?;
                u16::from_be_bytes(ext) as usize
            } else {
                let mut ext = [0u8; 8];
                self.read_exact_frame_bytes(&mut ext, "ws read len64")?;
                let n = u64::from_be_bytes(ext);
                if n > MAX_MESSAGE_BYTES as u64 {
                    return Err(format!("ws frame too large: {n} bytes"));
                }
                n as usize
            };

            if assembled.len().saturating_add(payload_len) > MAX_MESSAGE_BYTES {
                return Err("ws message exceeds 8 MiB limit".to_string());
            }

            let mask_key = if masked {
                let mut m = [0u8; 4];
                self.read_exact_frame_bytes(&mut m, "ws read mask")?;
                Some(m)
            } else {
                None
            };

            let mut payload = vec![0u8; payload_len];
            if payload_len > 0 {
                self.read_exact_frame_bytes(&mut payload, "ws read payload")?;
            }
            if let Some(m) = mask_key {
                for (i, b) in payload.iter_mut().enumerate() {
                    *b ^= m[i & 3];
                }
            }

            match opcode {
                0x8 => {
                    let _ = self.send_frame(0x8, &[]);
                    if payload.len() >= 2 {
                        let code = u16::from_be_bytes([payload[0], payload[1]]);
                        let reason = String::from_utf8_lossy(&payload[2..]).trim().to_string();
                        if code != 1000 {
                            return Err(if reason.is_empty() {
                                format!("ws closed ({code})")
                            } else {
                                format!("ws closed ({code}): {reason}")
                            });
                        }
                    }
                    return Ok(Some(WsMessage::Close));
                }
                0x9 => {
                    // Server Ping -> reply with Pong carrying identical payload.
                    let _ = self.send_frame(0xA, &payload);
                    continue;
                }
                0xA => return Ok(Some(WsMessage::Pong(payload))), // Server Pong (keepalive reply)
                0x0 => {
                    assembled.extend_from_slice(&payload);
                }
                0x1 | 0x2 => {
                    msg_opcode = Some(opcode);
                    assembled.extend_from_slice(&payload);
                }
                other => return Err(format!("unsupported ws opcode: {other}")),
            }

            if fin {
                return match msg_opcode.unwrap_or(0x1) {
                    0x1 => {
                        let s = String::from_utf8(assembled)
                            .map_err(|e| format!("ws text utf8: {e}"))?;
                        Ok(Some(WsMessage::Text(s)))
                    }
                    _ => Ok(Some(WsMessage::Binary(assembled))),
                };
            }
        }
    }
}

/// TLS WebSocket client connected to a remote `wss://` endpoint.
pub type TlsWsClient = WsTransport<TlsStream<TcpStream>>;

/// Connects to `wss://{host}:{port}{path_and_query}` using `native-tls` and completes RFC6455 upgrade.
pub fn connect_tls(
    host: &str,
    port: u16,
    path_and_query: &str,
    extra_headers: &[(&str, &str)],
    timeout: Duration,
) -> Result<TlsWsClient, String> {
    let addr = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("dns resolve {host}:{port}: {e}"))?
        .next()
        .ok_or_else(|| format!("no address resolved for {host}:{port}"))?;

    let tcp = TcpStream::connect_timeout(&addr, timeout)
        .map_err(|e| format!("tcp connect {host}:{port}: {e}"))?;
    let _ = tcp.set_read_timeout(Some(timeout));
    let _ = tcp.set_write_timeout(Some(timeout));

    let connector = TlsConnector::new().map_err(|e| format!("tls init: {e}"))?;
    let mut tls = connector
        .connect(host, tcp)
        .map_err(|e| format!("tls handshake {host}: {e}"))?;

    let key_bytes = pseudo_random_bytes::<16>(0x5A5A_1234);
    let client_key = base64_from_bytes(&key_bytes);
    let expected_accept = websocket_accept_key(&client_key);

    let mut req = format!(
        "GET {path_and_query} HTTP/1.1\r\n\
         Host: {host}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: {client_key}\r\n\
         Sec-WebSocket-Version: 13\r\n"
    );
    for (k, v) in extra_headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");

    tls.write_all(req.as_bytes())
        .map_err(|e| format!("ws handshake write: {e}"))?;
    tls.flush().map_err(|e| format!("ws handshake flush: {e}"))?;

    // Read HTTP response headers byte-by-byte until \r\n\r\n so we never over-read WS frame bytes.
    let mut header_buf = Vec::with_capacity(512);
    let mut byte = [0u8; 1];
    while !header_buf.ends_with(b"\r\n\r\n") {
        tls.read_exact(&mut byte)
            .map_err(|e| format!("ws handshake read: {e}"))?;
        header_buf.push(byte[0]);
        if header_buf.len() > 16 * 1024 {
            return Err("ws handshake response headers exceed 16 KiB".to_string());
        }
    }

    let resp = String::from_utf8_lossy(&header_buf);
    let first_line = resp.lines().next().unwrap_or("");
    if !first_line.contains(" 101 ") {
        return Err(format!("ws upgrade rejected: {first_line}"));
    }
    let accept_ok = resp.lines().any(|line| {
        if let Some((k, v)) = line.split_once(':') {
            k.trim().eq_ignore_ascii_case("sec-websocket-accept") && v.trim() == expected_accept
        } else {
            false
        }
    });
    if !accept_ok {
        return Err("ws upgrade missing or mismatched Sec-WebSocket-Accept".to_string());
    }

    // Use a short read timeout after handshake so the session loop flushes mic PCM and stop signals every ~40ms.
    let _ = tls.get_ref().set_read_timeout(Some(Duration::from_millis(40)));
    Ok(WsTransport::new(tls))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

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

    fn server_frame(fin: bool, opcode: u8, payload: &[u8]) -> Vec<u8> {
        let mut f = Vec::new();
        f.push(if fin { 0x80 } else { 0x00 } | (opcode & 0x0F));
        let len = payload.len();
        if len < 126 {
            f.push(len as u8);
        } else {
            f.push(126);
            f.extend_from_slice(&(len as u16).to_be_bytes());
        }
        f.extend_from_slice(payload);
        f
    }

    #[test]
    fn websocket_accept_key_matches_rfc6455_test_vector() {
        // RFC 6455 Section 1.3 official test vector.
        assert_eq!(
            websocket_accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn ws_transport_reassembles_fragments_auto_pongs_and_masks_client_frames() {
        let mut wire = Vec::new();
        // Fragment 1 (text, fin=false)
        wire.extend(server_frame(false, 0x1, "สวัสดี ".as_bytes()));
        // Interleaved Ping from server
        wire.extend(server_frame(true, 0x9, b"hb"));
        // Fragment 2 (continuation, fin=true)
        wire.extend(server_frame(true, 0x0, "HarkOS".as_bytes()));
        // Close frame
        wire.extend(server_frame(true, 0x8, &1000u16.to_be_bytes()));

        let mem = DuplexMem {
            rx: Cursor::new(wire),
            tx: Vec::new(),
        };
        let mut ws = WsTransport::new(mem);

        let msg = ws.recv_message().expect("recv").expect("some");
        assert_eq!(msg, WsMessage::Text("สวัสดี HarkOS".to_string()));

        // Verify Pong (0x8A) was sent back masked.
        assert_eq!(ws.stream.tx[0], 0x8A);
        assert_eq!(ws.stream.tx[1] & 0x80, 0x80);

        let close = ws.recv_message().expect("close").expect("some");
        assert_eq!(close, WsMessage::Close);

        // Verify send_text emits a masked text frame (0x81) with extended length for >125 bytes.
        let big = "a".repeat(200);
        ws.stream.tx.clear();
        ws.send_text(&big).expect("send_text");
        assert_eq!(ws.stream.tx[0], 0x81);
        assert_eq!(ws.stream.tx[1], 0x80 | 126);
        assert_eq!(u16::from_be_bytes([ws.stream.tx[2], ws.stream.tx[3]]), 200);
    }

    struct TimeoutStream;
    impl Read for TimeoutStream {
        fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "idle"))
        }
    }
    impl Write for TimeoutStream {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn ws_transport_retries_timed_out_reads_mid_payload() {
        struct SplitTimeoutStream {
            data: Vec<u8>,
            pos: usize,
            timeout_once: bool,
        }
        impl Read for SplitTimeoutStream {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.pos == 2 && self.timeout_once {
                    self.timeout_once = false;
                    return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "split packet"));
                }
                let rem = self.data.len().saturating_sub(self.pos);
                let n = rem.min(buf.len()).min(3);
                buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
                self.pos += n;
                Ok(n)
            }
        }
        impl Write for SplitTimeoutStream {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> { Ok(buf.len()) }
            fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
        }

        let wire = server_frame(true, 0x1, b"hello-after-timeout");
        let mut ws = WsTransport::new(SplitTimeoutStream {
            data: wire,
            pos: 0,
            timeout_once: true,
        });
        assert_eq!(
            ws.recv_message().expect("must retry mid-payload"),
            Some(WsMessage::Text("hello-after-timeout".to_string()))
        );
    }

    #[test]
    fn ws_transport_idle_timeout_returns_would_block() {
        let mut ws = WsTransport::new(TimeoutStream);
        let msg = ws.recv_message().expect("timeout should not error");
        assert_eq!(msg, Some(WsMessage::WouldBlock));
    }

    #[test]
    fn ws_transport_send_ping_and_recv_pong() {
        let wire = server_frame(true, 0xA, b"hk");
        let mem = DuplexMem {
            rx: Cursor::new(wire),
            tx: Vec::new(),
        };
        let mut ws = WsTransport::new(mem);
        ws.send_ping(b"hk").expect("send_ping");
        // Masked Ping frame: FIN|0x9 = 0x89, MASK|len(2) = 0x82
        assert_eq!(ws.stream.tx[0], 0x89);
        assert_eq!(ws.stream.tx[1], 0x82);
        assert_eq!(ws.stream.tx.len(), 2 + 4 + 2);

        let pong = ws.recv_message().expect("recv pong");
        assert_eq!(pong, Some(WsMessage::Pong(b"hk".to_vec())));
    }
}
