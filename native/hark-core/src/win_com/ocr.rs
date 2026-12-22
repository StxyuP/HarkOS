//! Native WinRT OCR (`Windows.Media.Ocr`) offline Thai + English reader.

use super::*;

    // -----------------------------------------------------------------------
    // 8c. Native WinRT OCR (`Windows.Media.Ocr` — offline, Thai + English)
    // -----------------------------------------------------------------------

    /// Returns the active WinRT OCR recognizer language tag (e.g. `"en-US"`), or empty if unavailable.
    pub fn ocr_profile_language() -> String {
        use windows::Media::Ocr::OcrEngine;
        let _com = ComGuard::init();
        OcrEngine::TryCreateFromUserProfileLanguages()
            .and_then(|e| e.RecognizerLanguage())
            .and_then(|l| l.LanguageTag())
            .map(|s| s.to_string())
            .unwrap_or_default()
    }

    pub fn ocr_window_hwnd(hwnd_raw: i64) -> Result<Vec<OcrLine>, String> {
        use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
        use windows::Media::Ocr::OcrEngine;
        use windows::Storage::Streams::DataWriter;

        let _com = ComGuard::init();
        let (win_left, win_top, w, h, bgra) = crate::win32_native::capture_window_bgra(hwnd_raw)?;
        let writer = DataWriter::new().map_err(|e| format!("DataWriter::new failed: {e}"))?;
        writer
            .WriteBytes(&bgra)
            .map_err(|e| format!("DataWriter::WriteBytes failed: {e}"))?;
        let ibuf = writer
            .DetachBuffer()
            .map_err(|e| format!("DataWriter::DetachBuffer failed: {e}"))?;
        let bmp = SoftwareBitmap::CreateCopyFromBuffer(
            &ibuf,
            BitmapPixelFormat::Bgra8,
            w,
            h,
        )
        .map_err(|e| format!("SoftwareBitmap::CreateCopyFromBuffer failed: {e}"))?;
        let engine = OcrEngine::TryCreateFromUserProfileLanguages()
            .map_err(|e| format!("OcrEngine::TryCreateFromUserProfileLanguages failed: {e}"))?;
        let res = engine
            .RecognizeAsync(&bmp)
            .map_err(|e| format!("OcrEngine::RecognizeAsync failed: {e}"))?
            .join()
            .map_err(|e| format!("OcrEngine join failed: {e}"))?;
        let lines = res
            .Lines()
            .map_err(|e| format!("OcrResult::Lines failed: {e}"))?;
        let n = lines.Size().unwrap_or(0);
        let mut out = Vec::with_capacity(n as usize);
        for i in 0..n {
            let Ok(line) = lines.GetAt(i) else { continue };
            let text = line
                .Text()
                .map(|s| collapse_ws_cap(&s.to_string(), 300))
                .unwrap_or_default();
            if text.is_empty() {
                continue;
            }
            let (mut min_x, mut min_y, mut max_x, mut max_y) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
            if let Ok(words) = line.Words() {
                let wn = words.Size().unwrap_or(0);
                for wi in 0..wn {
                    if let Ok(word) = words.GetAt(wi) {
                        if let Ok(br) = word.BoundingRect() {
                            let x1 = win_left + br.X.floor() as i32;
                            let y1 = win_top + br.Y.floor() as i32;
                            let x2 = win_left + (br.X + br.Width).ceil() as i32;
                            let y2 = win_top + (br.Y + br.Height).ceil() as i32;
                            min_x = min_x.min(x1);
                            min_y = min_y.min(y1);
                            max_x = max_x.max(x2);
                            max_y = max_y.max(y2);
                        }
                    }
                }
            }
            let rect = if min_x < max_x && min_y < max_y {
                [min_x, min_y, max_x, max_y]
            } else {
                [win_left, win_top, win_left + w, win_top + h]
            };
            out.push(OcrLine { text, rect });
        }
        Ok(out)
    }

    /// Captures live system audio output via native WASAPI loopback (`AUDCLNT_STREAMFLAGS_LOOPBACK`),
    /// resamples to 16 kHz mono PCM16, and writes a standard WAV file (zero `ffmpeg` / zero Stereo Mix).

    pub fn ocr_find_text_in_hwnd(hwnd_raw: i64, query: &str) -> Result<UiHit, String> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Err("OCR query is empty.".to_string());
        }
        let lines = ocr_window_hwnd(hwnd_raw)?;
        let mut best: Option<(i32, OcrLine)> = None;
        for line in lines {
            let lo = line.text.to_lowercase();
            let score = if lo == q {
                3
            } else if lo.contains(&q) {
                2
            } else if q.split_whitespace().all(|tok| !tok.is_empty() && lo.contains(tok)) {
                1
            } else {
                0
            };
            if score > 0 && best.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
                best = Some((score, line));
                if score == 3 {
                    break;
                }
            }
        }
        let Some((_, hit)) = best else {
            return Err(format!("WinRT OCR found no match for '{query}'."));
        };
        Ok(UiHit {
            cx: (hit.rect[0] + hit.rect[2]) / 2,
            cy: (hit.rect[1] + hit.rect[3]) / 2,
            name: hit.text,
            role: "ocr_text".to_string(),
            id: String::new(),
        })
    }

