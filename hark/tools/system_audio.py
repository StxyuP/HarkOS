"""Windows System Audio Loopback capture & Gemini live summary/translation.

Captures speaker/desktop audio (Zoom, YouTube, meetings, media) via sounddevice WASAPI loopback
or ffmpeg fallback, then optionally summarizes or translates the clip via Hark's Gemini KeyPool.
"""

from __future__ import annotations

import base64
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import wave
from typing import Any, Callable, Optional

_IS_WIN = os.name == "nt"
_CREATE_NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0x08000000) if _IS_WIN else 0


def clamp_duration(seconds: Any, *, default: float = 8.0) -> float:
    """Clamp system audio recording duration to safe bounds [1.0, 60.0] seconds."""
    try:
        val = float(seconds)
    except (TypeError, ValueError):
        val = default
    return max(1.0, min(60.0, val))


def _write_pcm16_wav(path: Path, pcm_bytes: bytes, sample_rate: int = 16000, channels: int = 1) -> None:
    """Write raw signed 16-bit PCM bytes into a standard WAV container."""
    with wave.open(str(path), "wb") as wf:
        wf.setnchannels(channels)
        wf.setsampwidth(2)
        wf.setframerate(sample_rate)
        wf.writeframes(pcm_bytes)


def capture_system_audio(seconds: float = 8.0, *, output_path: Optional[Path] = None) -> dict[str, Any]:
    """Record desktop speaker audio on Windows via sounddevice WASAPI loopback or ffmpeg fallback."""
    dur = clamp_duration(seconds)
    if not _IS_WIN:
        return {"error": "System audio loopback is only supported on Windows."}

    target = output_path or (Path(tempfile.gettempdir()) / f"hark_sys_audio_{os.getpid()}.wav")

    # 1. Try sounddevice WASAPI loopback if installed
    try:
        import sounddevice as sd  # type: ignore[import-not-found]
        import numpy as np  # type: ignore[import-not-found]

        dev = sd.default.device[1]
        info = sd.query_devices(dev, "output")
        sr = int(info.get("default_samplerate") or 48000)
        ch = min(2, max(1, int(info.get("max_output_channels") or 2)))
        extra = sd.WasapiSettings(loopback=True)
        frames = int(dur * sr)
        rec = sd.rec(frames, samplerate=sr, channels=ch, dtype="int16", device=dev, extra_settings=extra)
        sd.wait()
        _write_pcm16_wav(target, np.asarray(rec, dtype="int16").tobytes(), sample_rate=sr, channels=ch)
        return {"status": "ok", "path": str(target), "seconds": dur, "backend": "sounddevice_wasapi", "bytes": target.stat().st_size}
    except Exception:
        pass

    # 2. Fallback to ffmpeg if available with dshow stereo mix / virtual-audio-capturer
    ffmpeg = shutil.which("ffmpeg")
    if ffmpeg:
        for dev_name in ("virtual-audio-capturer", "Stereo Mix (Realtek(R) Audio)"):
            try:
                proc = subprocess.run(
                    [ffmpeg, "-y", "-f", "dshow", "-i", f"audio={dev_name}", "-t", f"{dur:.1f}", "-ar", "16000", "-ac", "1", str(target)],
                    capture_output=True, text=True, stdin=subprocess.DEVNULL,
                    timeout=dur + 10.0, creationflags=_CREATE_NO_WINDOW,
                )
                if proc.returncode == 0 and target.is_file() and target.stat().st_size > 100:
                    return {"status": "ok", "path": str(target), "seconds": dur, "backend": f"ffmpeg:{dev_name}", "bytes": target.stat().st_size}
            except Exception:
                continue

    return {
        "error": "No Windows WASAPI loopback backend available.",
        "hint": "Install 'pip install sounddevice numpy' (WASAPI loopback) or enable Stereo Mix with ffmpeg.",
    }


def summarize_system_audio(
    wav_path: str,
    prompt: str = "",
    *,
    requester: Optional[Callable[[str, str, dict[str, Any], int], dict[str, Any]]] = None,
) -> dict[str, Any]:
    """Send a captured WAV clip to Gemini via Hark KeyPool to summarize or translate."""
    p = Path(wav_path)
    if not p.is_file():
        return {"error": f"Audio file not found: {p}"}
    audio_b64 = base64.b64encode(p.read_bytes()).decode("ascii")
    instruction = str(prompt or "Listen to this computer audio clip and summarize what is being said concisely in Thai.").strip()

    from hark.llm import pool as pool_mod

    payload: dict[str, Any] = {
        "contents": [{
            "role": "user",
            "parts": [
                {"inlineData": {"mimeType": "audio/wav", "data": audio_b64}},
                {"text": instruction},
            ],
        }],
        "generationConfig": {"temperature": 0.2, "maxOutputTokens": 512},
    }

    def _call(key: str, model: str) -> dict[str, Any]:
        url = f"{pool_mod.API_ROOT}/v1beta/models/{model}:generateContent"
        if requester is not None:
            return requester(url, key, payload, 25)
        return pool_mod._post_json(url, key, payload, timeout=25)

    used_model, raw = pool_mod.POOL.call_with_fallback(pool_mod.FAST_TEXT_LADDER, _call, scope="audio")
    text, _ = pool_mod._extract_text_and_sources(raw)
    return {"status": "ok", "model": used_model, "summary": text.strip()}


def listen_and_summarize(
    seconds: float = 8.0,
    prompt: str = "",
    *,
    capture_fn: Optional[Callable[..., dict[str, Any]]] = None,
    summarize_fn: Optional[Callable[..., dict[str, Any]]] = None,
) -> dict[str, Any]:
    """Capture desktop speaker audio for ``seconds`` and return Gemini's summary/translation."""
    cap = (capture_fn or capture_system_audio)(seconds=seconds)
    if "error" in cap:
        return cap
    wav_path = str(cap.get("path") or "")
    try:
        res = (summarize_fn or summarize_system_audio)(wav_path, prompt=prompt)
        if "error" in res:
            return res
        return {
            "status": "ok",
            "op": "listen_audio",
            "seconds": cap.get("seconds"),
            "backend": cap.get("backend"),
            "summary": res.get("summary", ""),
            "model": res.get("model", ""),
        }
    finally:
        if capture_fn is None and wav_path:
            try:
                Path(wav_path).unlink(missing_ok=True)
            except OSError:
                pass
