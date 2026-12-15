"""Lean Windows OS Control Center, clipboard history/image, downloads, doctor, and watchers."""

from __future__ import annotations

import base64
import collections
import ctypes
import io
import os
import re
import shutil
import subprocess
import tempfile
import threading
import time
import uuid
from pathlib import Path
from typing import Any, Callable, Optional

_IS_WIN = os.name == "nt"
_CREATE_NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0x08000000) if _IS_WIN else 0

PROTECTED_PROCESSES = frozenset({
    "system", "idle", "registry", "smss", "csrss", "wininit", "services",
    "lsass", "lsaiso", "svchost", "winlogon", "dwm", "explorer", "fontdrvhost",
    "memory compression", "ntoskrnl", "audiodg", "sihost", "taskhostw",
    "ctfmon", "securityhealthservice", "msmpeng",
})

SYSTEM_OPS = frozenset({
    "volume", "mute", "unmute", "toggle_mute",
    "brightness", "dark_mode", "dnd",
    "lock", "sleep", "kill", "copy", "clip_history",
    "battery", "reveal", "paste", "notify", "listen_audio",
    "network", "screenshot_save", "empty_trash",
    "transform_selection", "capture", "brief", "region_ocr",
})

_TRANSFORM_PRESETS: dict[str, str] = {
    "translate_en": "Translate the text to natural, clear English. Return ONLY the translated text.",
    "translate_th": "แปลข้อความนี้เป็นภาษาไทยที่เป็นธรรมชาติและสละสลวย ส่งกลับเฉพาะข้อความที่แปลแล้วเท่านั้น",
    "fix_grammar": "Fix grammar, spelling, and clarity while preserving the original language and tone. Return ONLY the corrected text.",
    "summarize": "Summarize concisely in 1-3 short bullet points in the same language. Return ONLY the summary.",
    "shorter": "Make this shorter and punchier while preserving the core meaning and language. Return ONLY the rewritten text.",
    "formal": "Rewrite in a polished professional tone in the same language. Return ONLY the rewritten text.",
}


def infer_app_tone(active_app: str) -> str:
    """Infer Wispr-style writing tone guidance from the active app/window name."""
    low = str(active_app or "").strip().lower()
    if not low:
        return ""
    if any(k in low for k in ("line", "discord", "slack", "telegram", "messenger", "whatsapp")):
        return "casual, concise, natural chat tone"
    if any(k in low for k in ("outlook", "thunderbird", "gmail", "mail", "winword", "word", "google docs")):
        return "polite, clear, professional tone"
    if any(k in low for k in ("code", "cursor", "windowsterminal", "powershell", "cmd", "pycharm", "rider", "terminal")):
        return "technical precision; preserve code identifiers, flags, and English technical terms verbatim"
    return ""

_PARTIAL_SUFFIXES = frozenset({".crdownload", ".part", ".tmp"})
_IMAGE_SUFFIXES = frozenset({".png", ".jpg", ".jpeg", ".webp", ".bmp", ".gif"})
_SECRET_CLIP_RE = re.compile(
    r"(?:sk-[A-Za-z0-9]{16,}|AIza[0-9A-Za-z\-_]{25,}|gh[pousr]_[A-Za-z0-9]{20,}|"
    r"-----BEGIN [A-Z ]*PRIVATE KEY-----|xox[baprs]-[A-Za-z0-9\-]{12,}|"
    r"\b(?:api_key|password|secret_key)\s*[=:]\s*\S+)",
    re.I,
)

_CLIP_LOCK = threading.Lock()
_CLIP_HISTORY: collections.deque[dict[str, Any]] = collections.deque(maxlen=20)

_WATCH_LOCK = threading.Lock()
_WATCHERS: dict[str, dict[str, Any]] = {}


def _run_ps(script: str, timeout: float = 8.0) -> tuple[bool, str]:
    """Run one UTF-8 PowerShell snippet silently without flashing a console window."""
    if not _IS_WIN:
        return False, "PowerShell is only available on Windows."
    full = (
        "[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false);"
        "$OutputEncoding=[Text.UTF8Encoding]::new($false);"
        + script
    )
    try:
        proc = subprocess.run(
            ["powershell.exe", "-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", full],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            stdin=subprocess.DEVNULL,
            timeout=timeout,
            creationflags=_CREATE_NO_WINDOW,
        )
    except subprocess.TimeoutExpired:
        return False, "PowerShell timed out."
    except OSError as exc:
        return False, str(exc)
    out = (proc.stdout or "").strip()
    err = (proc.stderr or "").strip()
    if proc.returncode != 0:
        return False, err or out or f"exit {proc.returncode}"
    return True, out


def _clamp_pct(val: Any) -> Optional[int]:
    if val is None or val == "":
        return None
    try:
        return max(0, min(100, int(round(float(val)))))
    except (TypeError, ValueError):
        return None


def _parse_bool_arg(val: Any) -> str:
    if val is None or str(val).strip() == "":
        return "toggle"
    s = str(val).strip().lower()
    if s in ("on", "true", "1", "yes", "dark", "enable", "enabled"):
        return "on"
    if s in ("off", "false", "0", "no", "light", "disable", "disabled"):
        return "off"
    if s == "toggle":
        return "toggle"
    return "invalid"


# ── Clipboard history ring buffer ───────────────────────────────────────────────────────────────

def record_clipboard(text: str, *, is_secret: Optional[bool] = None) -> bool:
    """Append non-empty, non-secret text to the in-memory clipboard ring buffer."""
    raw = str(text or "")
    if not raw.strip():
        return False
    secret = bool(_SECRET_CLIP_RE.search(raw)) if is_secret is None else bool(is_secret)
    if secret:
        return False
    clip = raw[:1500]
    with _CLIP_LOCK:
        if _CLIP_HISTORY and _CLIP_HISTORY[0].get("text") == clip:
            return False
        _CLIP_HISTORY.appendleft({"text": clip, "chars": len(raw), "at": round(time.time(), 2)})
    return True


def get_clip_history(limit: int = 10) -> dict[str, Any]:
    """Return newest-first non-secret clipboard history items."""
    lim = max(1, min(int(limit or 10), 20))
    with _CLIP_LOCK:
        items = list(_CLIP_HISTORY)[:lim]
    return {"status": "ok", "count": len(items), "items": items}


class ClipboardWatcher:
    """Zero-CPU passive Windows clipboard watcher via GetClipboardSequenceNumber()."""

    def __init__(
        self,
        *,
        interval: float = 0.5,
        seq_fn: Optional[Callable[[], int]] = None,
        read_fn: Optional[Callable[[], str]] = None,
    ) -> None:
        self.interval = max(0.15, float(interval))
        self._seq_fn = seq_fn or (
            (lambda: int(ctypes.windll.user32.GetClipboardSequenceNumber())) if _IS_WIN else (lambda: 0)
        )
        self._read_fn = read_fn
        self._last_seq: int = 0
        self._stop = threading.Event()
        self._thread: Optional[threading.Thread] = None

    def poll_once(self) -> bool:
        """Check clipboard sequence number once; record new non-secret text if changed."""
        try:
            seq = int(self._seq_fn() or 0)
        except Exception:
            return False
        if seq == 0 or seq == self._last_seq:
            return False
        self._last_seq = seq
        try:
            if self._read_fn is not None:
                text = self._read_fn()
            else:
                from hark.tools.desktop_local import _get_clipboard_text
                text = _get_clipboard_text()
        except Exception:
            return False
        return record_clipboard(str(text or ""))

    def start(self) -> None:
        """Start daemon watcher thread (idempotent)."""
        if self._thread is not None and self._thread.is_alive():
            return
        self._stop.clear()

        def _loop() -> None:
            while not self._stop.wait(self.interval):
                self.poll_once()

        self._thread = threading.Thread(target=_loop, name="hark-clip-watch", daemon=True)
        self._thread.start()

    def stop(self) -> None:
        """Stop daemon watcher thread."""
        self._stop.set()


_CLIP_WATCHER: Optional[ClipboardWatcher] = None


def start_clipboard_watcher(interval: float = 0.5) -> ClipboardWatcher:
    """Start the process-wide passive clipboard history watcher."""
    global _CLIP_WATCHER
    if _CLIP_WATCHER is None:
        _CLIP_WATCHER = ClipboardWatcher(interval=interval)
    _CLIP_WATCHER.start()
    return _CLIP_WATCHER


def stop_clipboard_watcher() -> None:
    """Stop the process-wide passive clipboard history watcher if running."""
    if _CLIP_WATCHER is not None:
        _CLIP_WATCHER.stop()


# ── Windows Core Audio (master + per-app) ───────────────────────────────────────────────────────

_CORE_AUDIO_CS = r"""
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;

public static class HarkAudio {
    [ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")]
    private class MMDeviceEnumerator {}

    [Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IMMDeviceEnumerator {
        int NotImpl1();
        int GetDefaultAudioEndpoint(int dataFlow, int role, out IMMDevice ppDevice);
    }

    [Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IMMDevice {
        int Activate(ref Guid iid, int dwClsCtx, IntPtr pActivationParams, [MarshalAs(UnmanagedType.IUnknown)] out object ppInterface);
    }

    [Guid("5CDF2C82-841E-4546-9722-0CF74078229A"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IAudioEndpointVolume {
        int _0(); int _1(); int _2(); int _3();
        int SetMasterVolumeLevelScalar(float fLevel, ref Guid pguidEventContext);
        int _5();
        int GetMasterVolumeLevelScalar(out float pfLevel);
        int _7(); int _8(); int _9(); int _10();
        int SetMute([MarshalAs(UnmanagedType.Bool)] bool bMute, ref Guid pguidEventContext);
        int GetMute(out bool pbMute);
    }

    [Guid("77AA99A0-1BD6-484F-8BC7-2C654C9A9B6F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IAudioSessionManager2 {
        int _0(); int _1();
        int GetSessionEnumerator(out IAudioSessionEnumerator SessionEnum);
    }

    [Guid("E2F5BB11-0570-40CA-ACDD-3AA01277DEE8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IAudioSessionEnumerator {
        int GetCount(out int SessionCount);
        int GetSession(int SessionCount, out IAudioSessionControl Session);
    }

    [Guid("F4B1A599-7266-4319-A2CA-E70A79F08758"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IAudioSessionControl {
        int _0(); int _1(); int _2(); int _3(); int _4(); int _5(); int _6(); int _7(); int _8();
    }

    [Guid("bfb7ff88-7239-4fc9-8fa2-07c950be9c6d"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IAudioSessionControl2 {
        int _0(); int _1(); int _2(); int _3(); int _4(); int _5(); int _6(); int _7(); int _8();
        int _9(); int _10();
        int GetProcessId(out uint pRetVal);
    }

    [Guid("87CE5498-68D6-44E5-9215-6DA47EF883D8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface ISimpleAudioVolume {
        int SetMasterVolume(float fLevel, ref Guid EventContext);
        int GetMasterVolume(out float pfLevel);
        int SetMute([MarshalAs(UnmanagedType.Bool)] bool bMute, ref Guid EventContext);
        int GetMute(out bool pbMute);
    }

    private static IMMDevice DefaultRender() {
        var enumr = (IMMDeviceEnumerator)(new MMDeviceEnumerator());
        IMMDevice dev;
        Marshal.ThrowExceptionForHR(enumr.GetDefaultAudioEndpoint(0, 1, out dev));
        return dev;
    }

    public static string MasterOp(int pct, int muteMode) {
        var iid = typeof(IAudioEndpointVolume).GUID;
        object obj;
        Marshal.ThrowExceptionForHR(DefaultRender().Activate(ref iid, 23, IntPtr.Zero, out obj));
        var vol = (IAudioEndpointVolume)obj;
        var g = Guid.Empty;
        if (pct >= 0) vol.SetMasterVolumeLevelScalar(Math.Max(0, Math.Min(100, pct)) / 100.0f, ref g);
        bool curMute;
        vol.GetMute(out curMute);
        if (muteMode == 1) { vol.SetMute(true, ref g); curMute = true; }
        else if (muteMode == 0) { vol.SetMute(false, ref g); curMute = false; }
        else if (muteMode == 2) { curMute = !curMute; vol.SetMute(curMute, ref g); }
        float level;
        vol.GetMasterVolumeLevelScalar(out level);
        return ((int)Math.Round(level * 100.0f)) + "|" + (curMute ? "1" : "0");
    }

    public static string AppOp(string app, int pct, int muteMode) {
        var iid = typeof(IAudioSessionManager2).GUID;
        object obj;
        Marshal.ThrowExceptionForHR(DefaultRender().Activate(ref iid, 23, IntPtr.Zero, out obj));
        var mgr = (IAudioSessionManager2)obj;
        IAudioSessionEnumerator en;
        mgr.GetSessionEnumerator(out en);
        int count = 0;
        en.GetCount(out count);
        string needle = (app ?? "").Trim().ToLowerInvariant().Replace(".exe", "");
        var g = Guid.Empty;
        int matched = 0;
        int lastPct = -1;
        bool lastMute = false;
        for (int i = 0; i < count; i++) {
            IAudioSessionControl ctl;
            en.GetSession(i, out ctl);
            var ctl2 = ctl as IAudioSessionControl2;
            if (ctl2 == null) continue;
            uint pid = 0;
            ctl2.GetProcessId(out pid);
            if (pid == 0) continue;
            string pname = "";
            try { pname = Process.GetProcessById((int)pid).ProcessName.ToLowerInvariant(); } catch {}
            if (string.IsNullOrEmpty(pname) || !pname.Contains(needle)) continue;
            var sav = ctl as ISimpleAudioVolume;
            if (sav == null) continue;
            matched++;
            if (pct >= 0) sav.SetMasterVolume(Math.Max(0, Math.Min(100, pct)) / 100.0f, ref g);
            bool m;
            sav.GetMute(out m);
            if (muteMode == 1) { sav.SetMute(true, ref g); m = true; }
            else if (muteMode == 0) { sav.SetMute(false, ref g); m = false; }
            else if (muteMode == 2) { m = !m; sav.SetMute(m, ref g); }
            float lv;
            sav.GetMasterVolume(out lv);
            lastPct = (int)Math.Round(lv * 100.0f);
            lastMute = m;
        }
        return matched + "|" + lastPct + "|" + (lastMute ? "1" : "0");
    }
}
"""


def _audio_control(op: str, value: Any, target: str) -> dict[str, Any]:
    mute_mode = {"mute": 1, "unmute": 0, "toggle_mute": 2}.get(op, -1)
    pct = -1
    if op == "volume" and value is not None and str(value).strip() != "":
        pct = _clamp_pct(value)
        if pct is None:
            return {"error": "volume requires a percentage 0-100."}
    app = str(target or "").strip()
    if app and not re.fullmatch(r"[A-Za-z0-9._\- ]+", app):
        return {"error": "Invalid app name for audio control."}
    cs_b64 = base64.b64encode(_CORE_AUDIO_CS.encode("utf-8")).decode("ascii")
    if app:
        app_lit = app.replace("'", "''")
        call = f"[HarkAudio]::AppOp('{app_lit}', {pct}, {mute_mode})"
    else:
        call = f"[HarkAudio]::MasterOp({pct}, {mute_mode})"
    ps = (
        f"$cs=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{cs_b64}'));"
        "Add-Type -TypeDefinition $cs -Language CSharp;"
        f"Write-Output ({call})"
    )
    ok, out = _run_ps(ps, timeout=10.0)
    if not ok:
        return {"error": f"Audio control failed: {out}"}
    lines = [ln.strip() for ln in (out or "").splitlines() if ln.strip()]
    if not lines:
        return {"error": "Unexpected empty audio output."}
    parts = lines[-1].split("|")
    if app:
        try:
            matched, level, muted = int(parts[0]), int(parts[1]), parts[2] == "1"
        except (IndexError, ValueError):
            return {"error": f"Unexpected audio output: {out}"}
        if matched == 0:
            return {"error": f"No active audio session matched '{app}'."}
        return {"status": "ok", "op": op, "target": app, "sessions": matched, "volume": level, "muted": muted}
    try:
        level, muted = int(parts[0]), parts[1] == "1"
    except (IndexError, ValueError):
        return {"error": f"Unexpected audio output: {out}"}
    return {"status": "ok", "op": op, "volume": level, "muted": muted}


def _registry_toggle(path: str, names: tuple[str, ...], desired: str, *, active_is_zero: bool = True) -> tuple[bool, Any]:
    """Toggle one or more HKCU DWORD registry values in <1ms via stdlib winreg (zero PowerShell)."""
    want = _parse_bool_arg(desired)
    if want == "invalid":
        return False, "Value must be on, off, or toggle."
    if not _IS_WIN:
        return False, "Windows registry is only available on Windows."
    subkey = re.sub(r"^HKCU:\\", "", str(path or "").strip(), flags=re.I)
    if not subkey or not names:
        return False, "Registry path and value names are required."
    try:
        import winreg
        with winreg.CreateKey(winreg.HKEY_CURRENT_USER, subkey) as key:
            try:
                cur_raw, _ = winreg.QueryValueEx(key, names[0])
                cur_int = int(cur_raw)
                cur_on = (cur_int == 0) if active_is_zero else (cur_int != 0)
            except (FileNotFoundError, OSError, ValueError, TypeError):
                cur_on = False
            next_on = True if want == "on" else (False if want == "off" else (not cur_on))
            reg_val = (0 if next_on else 1) if active_is_zero else (1 if next_on else 0)
            for name in names:
                winreg.SetValueEx(key, name, 0, winreg.REG_DWORD, reg_val)
            return True, next_on
    except OSError as exc:
        return False, str(exc)


_SYSTEM_OP_ALIASES: dict[str, str] = {
    "vol": "volume",
    "sound": "volume",
    "bright": "brightness",
    "dark": "dark_mode",
    "do_not_disturb": "dnd",
    "silence": "mute",
    "open_folder": "reveal",
    "show_in_explorer": "reveal",
    "power": "battery",
    "toast": "notify",
    "system_audio": "listen_audio",
    "loopback": "listen_audio",
}


class _SYSTEM_POWER_STATUS(ctypes.Structure):
    _fields_ = [
        ("ACLineStatus", ctypes.c_byte),
        ("BatteryFlag", ctypes.c_byte),
        ("BatteryLifePercent", ctypes.c_byte),
        ("SystemStatusFlag", ctypes.c_byte),
        ("BatteryLifeTime", ctypes.c_uint32),
        ("BatteryFullLifeTime", ctypes.c_uint32),
    ]


def _get_battery_status() -> dict[str, Any]:
    """Return Windows AC/battery status in <1ms via pure Win32 GetSystemPowerStatus."""
    if not _IS_WIN:
        return {"error": "battery status requires Windows."}
    st = _SYSTEM_POWER_STATUS()
    if not ctypes.windll.kernel32.GetSystemPowerStatus(ctypes.byref(st)):
        return {"error": "GetSystemPowerStatus failed."}
    pct_raw = st.BatteryLifePercent & 0xFF
    percent = None if pct_raw == 255 else pct_raw
    plugged = (st.ACLineStatus & 0xFF) == 1
    charging = bool((st.BatteryFlag & 0xFF) & 8)
    no_battery = bool((st.BatteryFlag & 0xFF) & 128)
    return {
        "status": "ok",
        "op": "battery",
        "percent": percent,
        "plugged_in": plugged,
        "charging": charging,
        "no_battery": no_battery,
    }


def os_control(op: str, value: Any = None, target: str = "") -> dict[str, Any]:
    """Unified Windows OS control center: audio, brightness, theme, DND, lock/sleep, kill, copy."""
    raw = str(op or "").strip().lower()
    norm = _SYSTEM_OP_ALIASES.get(raw, raw)
    if norm not in SYSTEM_OPS:
        return {"error": f"Unknown system op '{op}'. Use {', '.join(sorted(SYSTEM_OPS))}."}

    if norm == "clip_history":
        lim = _clamp_pct(value) or 10
        return get_clip_history(limit=lim)

    if norm == "battery":
        return _get_battery_status()

    if norm == "listen_audio":
        from hark.tools.system_audio import listen_and_summarize
        return listen_and_summarize(seconds=value if value is not None else 8.0, prompt=str(target or ""))

    if norm == "reveal":
        raw_path = str(target or value or "").strip()
        if not raw_path:
            return {"error": "reveal requires a file or folder path in target or value."}
        from hark.tools.files import is_secret_path
        if is_secret_path(raw_path):
            return {"error": f"Refused: '{raw_path}' is blocked by secret policy."}
        p = Path(raw_path).expanduser()
        if not p.exists():
            return {"error": f"Path not found: {p}"}
        if not _IS_WIN:
            return {"status": "ok", "op": "reveal", "path": str(p)}
        cmd = ["explorer.exe", f"/select,{p.resolve()}"] if p.is_file() else ["explorer.exe", str(p.resolve())]
        try:
            subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        except OSError as exc:
            return {"error": f"Could not open Explorer: {exc}"}
        return {"status": "ok", "op": "reveal", "path": str(p.resolve())}

    if norm == "paste":
        payload = str(value if value is not None else target)
        if not payload:
            return {"error": "paste needs text in value or target."}
        if _SECRET_CLIP_RE.search(payload):
            return {"error": "Refused: paste text matched secret pattern."}
        if not _IS_WIN:
            return {"status": "ok", "op": "paste", "chars": len(payload)}
        from hark.tools.desktop import desktop_type
        typed = desktop_type(payload)
        if "error" in typed:
            return typed
        return {"status": "ok", "op": "paste", "chars": len(payload), "clipboard_restored": typed.get("clipboard_restored", False)}

    if norm == "notify":
        clean_ctrl = lambda s: re.sub(r"[\r\n\t\x00]+", " ", str(s or "")).strip()
        title = clean_ctrl(target or "HarkOS")[:80]
        msg = clean_ctrl(value if value is not None else "")[:240]
        if not msg:
            return {"error": "notify requires message text in value."}
        if not _IS_WIN:
            return {"status": "ok", "op": "notify", "title": title, "message": msg}
        t_esc = title.replace("'", "''")
        m_esc = msg.replace("'", "''")
        ps = (
            "Add-Type -AssemblyName System.Windows.Forms,System.Drawing;"
            "$n=New-Object System.Windows.Forms.NotifyIcon;"
            "$n.Icon=[System.Drawing.SystemIcons]::Information;$n.Visible=$true;"
            f"$n.ShowBalloonTip(4000,'{t_esc}','{m_esc}',[System.Windows.Forms.ToolTipIcon]::Info);"
            "Start-Sleep -Milliseconds 300;$n.Dispose()"
        )
        encoded = base64.b64encode(ps.encode("utf-16-le")).decode("ascii")
        try:
            subprocess.Popen(
                ["powershell.exe", "-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-EncodedCommand", encoded],
                stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                creationflags=_CREATE_NO_WINDOW,
            )
        except OSError as exc:
            return {"error": f"Could not show notification: {exc}"}
        return {"status": "ok", "op": "notify", "title": title, "message": msg}

    if norm == "copy":
        payload = str(value if value is not None else target)
        if not payload:
            return {"error": "copy needs text in value or target."}
        if not _IS_WIN:
            record_clipboard(payload)
            return {"status": "ok", "op": "copy", "chars": len(payload), "history_saved": not bool(_SECRET_CLIP_RE.search(payload))}
        from hark.tools.desktop import _clipboard_set_text
        if not _clipboard_set_text(payload):
            return {"error": "Could not set Windows clipboard."}
        saved = record_clipboard(payload)
        return {"status": "ok", "op": "copy", "chars": len(payload), "history_saved": saved}

    if norm == "network":
        return _network_status()

    if norm == "capture":
        return _quick_capture(str(value if value is not None else target))

    if norm == "brief":
        return _daily_brief()

    if norm == "transform_selection":
        if not _IS_WIN:
            return {"error": "transform_selection requires Windows."}
        inst = str(value if value is not None else (target or "fix_grammar")).strip() or "fix_grammar"
        return _transform_selection(inst)

    if norm == "region_ocr":
        spec = str(value if value is not None else target).strip()
        if "|" in spec:
            rect_part, q_part = spec.split("|", 1)
        else:
            rect_part, q_part = spec, ""
        nums = [int(v.strip()) for v in rect_part.split(",") if v.strip().lstrip("-").isdigit()]
        if len(nums) != 4:
            return {"error": "region_ocr requires 'x1,y1,x2,y2' (optional '|question')."}
        from hark.tools import vision as vis_mod
        res = vis_mod.capture_region_ocr((nums[0], nums[1], nums[2], nums[3]), question=q_part.strip())
        if res.get("status") == "ok" and res.get("text") and not _SECRET_CLIP_RE.search(str(res["text"])):
            try:
                if _IS_WIN:
                    from hark.tools.desktop import _clipboard_set_text
                    _clipboard_set_text(str(res["text"]))
                record_clipboard(str(res["text"]), is_secret=False)
                res["copied"] = True
            except Exception:
                pass
        return res

    if norm == "screenshot_save":
        mode = str(value or target or "desktop").strip().lower()
        return _screenshot_save(mode=mode)

    if norm == "empty_trash":
        if not _IS_WIN:
            return {"error": "empty_trash requires Windows."}
        return _empty_trash()

    if norm == "kill":
        raw_t = str(target or value or "").strip()
        if not raw_t:
            return {"error": "kill requires target process name or PID."}
        stem = raw_t.lower().removesuffix(".exe").strip()
        if stem in PROTECTED_PROCESSES or raw_t == str(os.getpid()):
            return {"error": f"Refused: '{raw_t}' is a protected system or host process."}
        if not _IS_WIN:
            return {"error": "Process termination requires Windows."}
        if not re.fullmatch(r"[A-Za-z0-9._\- ]+", raw_t):
            return {"error": "Invalid process name or PID."}
        cmd = ["taskkill", "/F", "/PID", raw_t] if raw_t.isdigit() else [
            "taskkill", "/F", "/IM", raw_t if raw_t.lower().endswith(".exe") else f"{raw_t}.exe"
        ]
        try:
            proc = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8", errors="replace",
                                  stdin=subprocess.DEVNULL, timeout=8, creationflags=_CREATE_NO_WINDOW)
        except (OSError, subprocess.SubprocessError) as exc:
            return {"error": f"taskkill failed: {exc}"}
        if proc.returncode != 0:
            return {"error": (proc.stderr or proc.stdout or f"taskkill failed ({proc.returncode})").strip()}
        return {"status": "ok", "op": "kill", "target": raw_t, "detail": (proc.stdout or "terminated").strip()}

    if not _IS_WIN:
        return {"error": f"OS control '{norm}' requires Windows."}

    if norm in ("volume", "mute", "unmute", "toggle_mute"):
        return _audio_control(norm, value, target)

    if norm == "brightness":
        if value is None or str(value).strip() == "":
            ok, out = _run_ps("$b=Get-WmiObject -Namespace root/WMI -Class WmiMonitorBrightness -ErrorAction Stop;"
                              "Write-Output ([int]($b|Select-Object -First 1).CurrentBrightness)")
            if not ok:
                return {"error": f"Brightness read unavailable (external monitors may not support WMI): {out}"}
            lines = [ln.strip() for ln in (out or "").splitlines() if ln.strip()]
            try:
                cur_b = int(lines[-1])
            except (IndexError, ValueError):
                return {"error": f"Unexpected brightness output: {out}"}
            return {"status": "ok", "op": "brightness", "brightness": cur_b}
        pct = _clamp_pct(value)
        if pct is None:
            return {"error": "brightness requires a percentage 0-100."}
        ok, out = _run_ps(f"$m=Get-WmiObject -Namespace root/WMI -Class WmiMonitorBrightnessMethods -ErrorAction Stop;"
                          f"foreach($i in $m){{$i.WmiSetBrightness(1,{pct})|Out-Null}};Write-Output {pct}")
        if not ok:
            return {"error": f"Brightness control unavailable (external monitors may not support DDC/WMI): {out}"}
        return {"status": "ok", "op": "brightness", "brightness": pct}

    if norm == "dark_mode":
        ok, res = _registry_toggle(
            r"HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            ("AppsUseLightTheme", "SystemUsesLightTheme"),
            str(value or target or "toggle"),
            active_is_zero=True,
        )
        return {"status": "ok", "op": "dark_mode", "dark_mode": bool(res)} if ok else {"error": f"dark_mode failed: {res}"}

    if norm == "dnd":
        ok, res = _registry_toggle(
            r"HKCU:\Software\Microsoft\Windows\CurrentVersion\Notifications\Settings",
            ("NOC_GLOBAL_SETTING_TOASTS_ENABLED",),
            str(value or target or "toggle"),
            active_is_zero=True,
        )
        return {"status": "ok", "op": "dnd", "dnd": bool(res)} if ok else {"error": f"dnd failed: {res}"}

    if norm == "lock":
        ctypes.windll.user32.LockWorkStation()
        return {"status": "ok", "op": "lock"}

    # norm == "sleep"
    ctypes.windll.powrprof.SetSuspendState(0, 0, 0)
    return {"status": "ok", "op": "sleep"}


def _network_status() -> dict[str, Any]:
    """Return local IP, online reachability, and Windows Wi-Fi SSID/signal."""
    import socket

    local_ip = ""
    online = False
    try:
        sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        try:
            sock.settimeout(0.5)
            sock.connect(("8.8.8.8", 80))
            local_ip = str(sock.getsockname()[0] or "")
            online = bool(local_ip)
        finally:
            sock.close()
    except OSError:
        online = False

    ssid = ""
    signal = ""
    if _IS_WIN:
        try:
            proc = subprocess.run(
                ["netsh", "wlan", "show", "interfaces"],
                capture_output=True, text=True, encoding="utf-8", errors="replace",
                stdin=subprocess.DEVNULL, timeout=2.0, creationflags=_CREATE_NO_WINDOW,
            )
            if proc.returncode == 0:
                for line in (proc.stdout or "").splitlines():
                    if not ssid and re.match(r"^\s*SSID\s*:", line):
                        ssid = line.split(":", 1)[1].strip()
                    elif not signal and re.match(r"^\s*Signal\s*:", line):
                        signal = line.split(":", 1)[1].strip()
        except (OSError, subprocess.TimeoutExpired):
            pass
    return {"status": "ok", "op": "network", "online": online, "local_ip": local_ip, "ssid": ssid, "signal": signal}


def _screenshot_save(mode: str = "desktop", out_dir: Optional[Path] = None) -> dict[str, Any]:
    """Capture desktop/window/cursor screenshot and save JPEG to ~/Pictures/HarkOS."""
    from hark.tools import vision as vis_mod

    norm_mode = mode if mode in ("desktop", "window", "cursor") else "desktop"
    cap = vis_mod.capture_smart(mode=norm_mode)
    if not isinstance(cap, dict) or "error" in cap or not cap.get("image"):
        err = cap.get("error") if isinstance(cap, dict) else "Screenshot capture failed."
        return {"error": str(err or "Screenshot capture failed.")}
    raw = base64.b64decode(str(cap["image"]))
    folder = Path(out_dir) if out_dir is not None else (Path.home() / "Pictures" / "HarkOS")
    folder.mkdir(parents=True, exist_ok=True)
    dest = folder / f"hark-{time.strftime('%Y%m%d-%H%M%S')}.jpg"
    dest.write_bytes(raw)
    return {"status": "ok", "op": "screenshot_save", "path": str(dest), "bytes": len(raw), "mode": norm_mode}


def _empty_trash() -> dict[str, Any]:
    """Empty the Windows Recycle Bin silently via pure Win32 SHEmptyRecycleBinW."""
    flags = 0x00000001 | 0x00000002 | 0x00000004  # NOCONFIRMATION | NOPROGRESSUI | NOSOUND
    rc = int(ctypes.windll.shell32.SHEmptyRecycleBinW(0, None, flags))
    if rc in (0, -2147418113, 0x8000FFFF):
        return {"status": "ok", "op": "empty_trash", "already_empty": rc != 0}
    return {"error": f"SHEmptyRecycleBinW failed ({rc})"}


def _transform_selection(
    instruction: str = "fix_grammar",
    *,
    active_app: Optional[str] = None,
    clipboard_read_fn: Optional[Callable[[], str]] = None,
    clipboard_write_fn: Optional[Callable[[str], Any]] = None,
    hotkey_fn: Optional[Callable[[str], Any]] = None,
    type_fn: Optional[Callable[[str], Any]] = None,
    llm_fn: Optional[Callable[..., dict[str, Any]]] = None,
) -> dict[str, Any]:
    """Copy highlighted text, transform with Gemini (auto-toned), paste in place, and restore clipboard."""
    from hark.tools import desktop, desktop_local

    read_clip = clipboard_read_fn or desktop_local._get_clipboard_text
    write_clip = clipboard_write_fn or desktop._clipboard_set_text
    send_hotkey = hotkey_fn or desktop.desktop_hotkey
    send_type = type_fn or desktop.desktop_type
    call_llm = llm_fn
    if call_llm is None:
        from hark.llm import pool as pool_mod
        call_llm = pool_mod.generate_multimodal

    orig_clip = ""
    try:
        orig_clip = str(read_clip() or "")
    except Exception:
        orig_clip = ""

    try:
        hk = send_hotkey("ctrl+c")
        if isinstance(hk, dict) and "error" in hk:
            return hk
        if hotkey_fn is None:
            time.sleep(0.09)
        try:
            selected = str(read_clip() or "").strip()
        except Exception as exc:
            return {"error": f"Could not read selected text from clipboard: {exc}"}
        if not selected:
            return {"error": "No text selected (clipboard unchanged). Highlight text first."}
        if _SECRET_CLIP_RE.search(selected):
            return {"refused": True, "layer": "secrets", "reason": "Selected text looks like a secret/credential; refused to send to LLM."}
        norm_inst = str(instruction or "fix_grammar").strip() or "fix_grammar"
        prompt = _TRANSFORM_PRESETS.get(norm_inst.lower(), f"{norm_inst}. Return ONLY the transformed text.")
        app_ctx = active_app
        if app_ctx is None and _IS_WIN:
            try:
                from hark.tools.win_windows import get_passive_context
                pctx = get_passive_context()
                app_ctx = f"{pctx.get('process', '')} {pctx.get('title', '')}".strip()
            except Exception:
                app_ctx = ""
        tone = infer_app_tone(app_ctx or "")
        if tone and norm_inst.lower() in ("fix_grammar", "shorter"):
            prompt = f"{prompt} Context tone: {tone}."
        out = call_llm([{"text": f"{prompt}\n\n---\n{selected[:4000]}"}], scope="transform")
        if not isinstance(out, dict) or "error" in out or not str(out.get("text") or "").strip():
            err = out.get("error") if isinstance(out, dict) else "Transform failed."
            return {"error": str(err or "Transform returned empty text.")}
        out_text = str(out["text"]).strip()
        tp = send_type(out_text)
        if isinstance(tp, dict) and "error" in tp:
            return tp
        return {
            "status": "ok",
            "op": "transform_selection",
            "instruction": norm_inst,
            "input_chars": len(selected),
            "output_chars": len(out_text),
            "preview": out_text[:120],
            **({"tone": tone} if tone else {}),
        }
    finally:
        if orig_clip:
            try:
                write_clip(orig_clip)
            except Exception:
                pass


def _quick_capture(
    note: str = "",
    *,
    capture_file: Optional[Path] = None,
    ctx_fn: Optional[Callable[[], dict[str, str]]] = None,
) -> dict[str, Any]:
    """Append a timestamped context-tagged quick note to ~/.hark/captures.md (or list recent)."""
    from hark.core.paths import resolve_user_paths

    path = Path(capture_file) if capture_file is not None else (resolve_user_paths().root / "captures.md")
    clean = " ".join(str(note or "").split()).strip()
    if not clean or clean.lower() == "list":
        if not path.is_file():
            return {"status": "ok", "op": "capture", "mode": "list", "count": 0, "items": [], "path": str(path)}
        lines = [ln.strip() for ln in path.read_text(encoding="utf-8", errors="replace").splitlines() if ln.strip()]
        recent = lines[-10:]
        return {"status": "ok", "op": "capture", "mode": "list", "count": len(recent), "items": recent, "path": str(path)}
    if _SECRET_CLIP_RE.search(clean):
        return {"refused": True, "layer": "secrets", "reason": "Capture looks like a secret/credential; refused to save."}
    ctx: dict[str, str] = {}
    try:
        if ctx_fn is not None:
            ctx = ctx_fn() or {}
        else:
            from hark.tools.win_windows import get_passive_context
            ctx = get_passive_context()
    except Exception:
        ctx = {}
    proc = str(ctx.get("process") or "").removesuffix(".exe").strip()
    title = str(ctx.get("title") or "").strip()[:60]
    tag = f"{proc}: {title}" if proc and title else (proc or title or "desktop")
    entry = f"- **{time.strftime('%Y-%m-%d %H:%M')}** [{tag}] {clean}\n"
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("a", encoding="utf-8") as fh:
        fh.write(entry)
    return {"status": "ok", "op": "capture", "path": str(path), "saved": clean, "context": tag}


def _daily_brief(*, capture_file: Optional[Path] = None) -> dict[str, Any]:
    """Return a <50ms 100% local situational brief (time, battery, network, downloads, captures)."""
    from hark.tools.win_windows import get_passive_context

    dl = recent_downloads(limit=3)
    caps = _quick_capture("list", capture_file=capture_file)
    return {
        "status": "ok",
        "op": "brief",
        "time": time.strftime("%Y-%m-%d %H:%M:%S"),
        "active_window": get_passive_context() if _IS_WIN else {"process": "", "title": ""},
        "battery": os_control("battery") if _IS_WIN else {},
        "network": _network_status(),
        "recent_downloads": dl.get("files", []) if isinstance(dl, dict) else [],
        "recent_captures": (caps.get("items") or [])[-5:] if isinstance(caps, dict) else [],
    }


# ── Smart clipboard image ───────────────────────────────────────────────────────────────────────

def capture_clipboard_image(max_width: int = 1280) -> dict[str, Any]:
    """Extract an image (or copied image file) from the clipboard as JPEG base64."""
    if not _IS_WIN:
        return {"error": "Clipboard image capture is only available on Windows."}
    limit = max(320, min(int(max_width or 1280), 2560))
    try:
        from PIL import Image, ImageGrab  # type: ignore

        clip = ImageGrab.grabclipboard()
        img = None
        owned_img = False
        if isinstance(clip, Image.Image):
            img = clip
        elif isinstance(clip, list) and clip:
            first = Path(str(clip[0]))
            if first.is_file() and first.suffix.lower() in _IMAGE_SUFFIXES:
                img = Image.open(first)
                owned_img = True
        if img is not None:
            try:
                work = img
                if work.width > limit:
                    ratio = limit / float(work.width)
                    work = work.resize((limit, max(1, int(work.height * ratio))))
                buf = io.BytesIO()
                work.convert("RGB").save(buf, format="JPEG", quality=80)
                raw = buf.getvalue()
                return {
                    "image": base64.b64encode(raw).decode("ascii"),
                    "mime": "image/jpeg",
                    "bytes": len(raw),
                    "width": work.width,
                    "height": work.height,
                    "mode": "clipboard",
                }
            finally:
                if owned_img:
                    img.close()
        return {"error": "No image found in the clipboard."}
    except ImportError:
        pass
    except Exception as exc:
        return {"error": f"Could not read clipboard image: {exc}"}

    tmp = Path(tempfile.mkdtemp(prefix="hark-clipimg-"))
    out_path = tmp / "clip.jpg"
    try:
        ps = (
            "Add-Type -AssemblyName System.Windows.Forms,System.Drawing;"
            "$img=[Windows.Forms.Clipboard]::GetImage();"
            "if($null -eq $img){Write-Output 'NO_IMAGE';exit 0}"
            f"$img.Save('{str(out_path).replace(chr(39), chr(39)*2)}',[Drawing.Imaging.ImageFormat]::Jpeg);"
            "Write-Output 'OK'"
        )
        ok, out = _run_ps(ps, timeout=8.0)
        if not ok or not out.endswith("OK") or not out_path.is_file():
            return {"error": "No image found in the clipboard."}
        raw = out_path.read_bytes()
        return {"image": base64.b64encode(raw).decode("ascii"), "mime": "image/jpeg", "bytes": len(raw), "mode": "clipboard"}
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


# ── Recent downloads ────────────────────────────────────────────────────────────────────────────

def recent_downloads(
    limit: int = 10,
    query: str = "",
    downloads_dir: Optional[Path] = None,
) -> dict[str, Any]:
    """List newest files in ~/Downloads without walking the entire user profile."""
    root = Path(downloads_dir) if downloads_dir is not None else (Path.home() / "Downloads")
    if not root.is_dir():
        return {"error": f"Downloads folder not found: {root}"}
    lim = max(1, min(int(limit or 10), 30))
    q = str(query or "").strip().lower()
    now = time.time()
    rows: list[tuple[float, dict[str, Any]]] = []
    try:
        with os.scandir(root) as it:
            for entry in it:
                name = entry.name
                if not name or name.startswith(".") or name.lower() == "desktop.ini":
                    continue
                if q and q not in name.lower():
                    continue
                try:
                    if not entry.is_file(follow_symlinks=False):
                        continue
                    st = entry.stat(follow_symlinks=False)
                except OSError:
                    continue
                suffix = Path(name).suffix.lower()
                rows.append((
                    float(st.st_mtime),
                    {
                        "name": name,
                        "path": str(Path(entry.path)),
                        "size_bytes": int(st.st_size),
                        "modified_ago_sec": max(0, round(now - st.st_mtime)),
                        "in_progress": suffix in _PARTIAL_SUFFIXES,
                    },
                ))
    except OSError as exc:
        return {"error": f"Could not list Downloads: {exc}"}
    rows.sort(key=lambda r: r[0], reverse=True)
    files = [r[1] for r in rows[:lim]]
    return {"status": "ok", "dir": str(root), "count": len(files), "files": files}


# ── Everything (es.exe) accelerator ─────────────────────────────────────────────────────────────

def everything_find(pattern: str, root: str, limit: int = 40) -> Optional[list[dict[str, Any]]]:
    """Optional instant file lookup via Voidtools Everything CLI (es.exe). Returns None to fall back."""
    if not _IS_WIN:
        return None
    es = shutil.which("es") or shutil.which("es.exe")
    if not es:
        return None
    pat = str(pattern or "").strip()
    if not pat:
        return None
    base = Path(root).resolve()
    lim = max(1, min(int(limit or 40), 200))
    try:
        proc = subprocess.run(
            [es, "-n", str(max(lim * 2, 40)), "-path", str(base), pat],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            stdin=subprocess.DEVNULL,
            timeout=3,
            creationflags=_CREATE_NO_WINDOW,
        )
    except (OSError, subprocess.SubprocessError):
        return None
    if proc.returncode != 0:
        return None

    from hark.tools.files import _SKIP_DIRS, _is_backup, is_secret_path

    hits: list[dict[str, Any]] = []
    for raw_line in (proc.stdout or "").splitlines():
        cand = Path(raw_line.strip())
        if not raw_line.strip():
            continue
        try:
            if cand.is_symlink() or not cand.is_file():
                continue
            res = cand.resolve()
            if res != base and base not in res.parents:
                continue
            rel = res.relative_to(base)
        except (OSError, ValueError):
            continue
        if any(part in _SKIP_DIRS for part in rel.parts[:-1]):
            continue
        if _is_backup(res.name) or is_secret_path(res):
            continue
        hits.append({"path": str(res), "rel": rel.as_posix(), "name": res.name})
        if len(hits) >= lim:
            break
    return hits or None


# ── System Doctor (CPU, RAM, listening TCP ports, monitors) ─────────────────────────────────────

def _win_memory_and_disk() -> dict[str, float]:
    class _MEMORYSTATUSEX(ctypes.Structure):
        _fields_ = [
            ("dwLength", ctypes.c_ulong),
            ("dwMemoryLoad", ctypes.c_ulong),
            ("ullTotalPhys", ctypes.c_ulonglong),
            ("ullAvailPhys", ctypes.c_ulonglong),
            ("ullTotalPageFile", ctypes.c_ulonglong),
            ("ullAvailPageFile", ctypes.c_ulonglong),
            ("ullTotalVirtual", ctypes.c_ulonglong),
            ("ullAvailVirtual", ctypes.c_ulonglong),
            ("ullAvailExtendedVirtual", ctypes.c_ulonglong),
        ]

    ms = _MEMORYSTATUSEX()
    ms.dwLength = ctypes.sizeof(ms)
    out: dict[str, float] = {}
    if ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(ms)):
        gb = 1024.0 ** 3
        total = round(ms.ullTotalPhys / gb, 2)
        free = round(ms.ullAvailPhys / gb, 2)
        out["ram_total_gb"] = total
        out["ram_free_gb"] = free
        out["ram_used_gb"] = round(total - free, 2)
        out["ram_pct"] = float(ms.dwMemoryLoad)
    try:
        usage = shutil.disk_usage(os.environ.get("SystemDrive", "C:") + "\\")
        gb = 1024.0 ** 3
        out["disk_total_gb"] = round(usage.total / gb, 1)
        out["disk_free_gb"] = round(usage.free / gb, 1)
    except OSError:
        pass
    try:
        get_tick = ctypes.windll.kernel32.GetTickCount64
        get_tick.restype = ctypes.c_uint64
        ms_up = int(get_tick())
        out["uptime_hours"] = round(ms_up / 3_600_000.0, 1)
    except Exception:
        pass
    return out


def _fast_top_ram_processes(limit: int = 8) -> list[dict[str, Any]]:
    proc = subprocess.run(
        ["tasklist", "/FO", "CSV", "/NH"],
        capture_output=True, text=True, encoding="utf-8", errors="replace",
        stdin=subprocess.DEVNULL, timeout=4.0, creationflags=_CREATE_NO_WINDOW,
    )
    if proc.returncode != 0:
        return []
    rows: list[dict[str, Any]] = []
    for line in (proc.stdout or "").splitlines():
        cols = [c.strip('"') for c in line.split('","')]
        if len(cols) < 5:
            continue
        name = cols[0].removesuffix(".exe").removesuffix(".EXE")
        try:
            pid = int(cols[1])
        except ValueError:
            pid = 0
        mem_digits = re.sub(r"[^0-9]", "", cols[4])
        ram_mb = round(int(mem_digits) / 1024.0, 1) if mem_digits else 0.0
        rows.append({"name": name, "pid": pid, "ram_mb": ram_mb})
    rows.sort(key=lambda r: r["ram_mb"], reverse=True)
    return rows[:limit]


def system_doctor(limit: int = 8) -> dict[str, Any]:
    """Return fast native RAM/disk/uptime metrics, top RAM processes, and monitors (<250ms, no PowerShell)."""
    from hark.tools.win_windows import list_monitors

    lim = max(1, min(int(limit or 8), 20))
    monitors = list_monitors()
    if not _IS_WIN:
        return {"status": "ok", "monitors": monitors, "note": "Windows metrics unavailable on this OS."}
    data: dict[str, Any] = {"status": "ok", "monitors": monitors}
    data.update(_win_memory_and_disk())
    try:
        data["top_ram"] = _fast_top_ram_processes(lim)
    except (OSError, subprocess.SubprocessError) as exc:
        data["top_ram"] = []
        data["top_ram_error"] = str(exc)
    return data


# ── Process / Download Watchers ─────────────────────────────────────────────────────────────────

def _process_running(target: str) -> bool:
    if not _IS_WIN:
        return False
    raw = str(target or "").strip()
    if not raw:
        return False
    try:
        proc = subprocess.run(
            ["tasklist", "/FO", "CSV", "/NH"],
            capture_output=True, text=True, encoding="utf-8", errors="replace",
            stdin=subprocess.DEVNULL, timeout=5, creationflags=_CREATE_NO_WINDOW,
        )
    except (OSError, subprocess.SubprocessError):
        return False
    if proc.returncode != 0:
        return False
    needle = raw.lower().removesuffix(".exe")
    for line in (proc.stdout or "").splitlines():
        cols = [c.strip('"') for c in line.split('","')]
        if len(cols) >= 2:
            pname = cols[0].lower().removesuffix(".exe")
            pid = cols[1]
            if (raw.isdigit() and pid == raw) or (not raw.isdigit() and needle in pname):
                return True
    return False


def _scan_download_state(target: str, downloads_dir: Optional[Path] = None) -> dict[str, Any]:
    root = Path(downloads_dir) if downloads_dir is not None else (Path.home() / "Downloads")
    q = str(target or "").strip().lower()
    partials: list[str] = []
    files: dict[str, int] = {}
    if not root.is_dir():
        return {"partials": partials, "files": files}
    try:
        with os.scandir(root) as it:
            for entry in it:
                name = entry.name
                if not name or name.startswith(".") or name.lower() == "desktop.ini":
                    continue
                if q and q not in name.lower():
                    continue
                try:
                    if not entry.is_file(follow_symlinks=False):
                        continue
                    size = int(entry.stat(follow_symlinks=False).st_size)
                except OSError:
                    continue
                if Path(name).suffix.lower() in _PARTIAL_SUFFIXES:
                    partials.append(name)
                else:
                    files[name] = size
    except OSError:
        pass
    return {"partials": sorted(partials), "files": files}


def watch_target(
    kind: str,
    target: str = "",
    *,
    label: str = "",
    timeout_sec: float = 3600.0,
    poll_sec: float = 3.0,
    on_done: Optional[Callable[[str], None]] = None,
    watchers: Optional[dict[str, dict[str, Any]]] = None,
    check_fn: Optional[Callable[[], Any]] = None,
    downloads_dir: Optional[Path] = None,
) -> dict[str, Any]:
    """Watch in the background until a process exits or a download finishes, then fire ``on_done``."""
    kind_norm = str(kind or "").strip().lower()
    if kind_norm not in ("process", "download"):
        return {"error": "watch kind must be 'process' or 'download'."}
    targ = str(target or "").strip()
    if kind_norm == "process" and not targ:
        return {"error": "Watching a process requires target=<process name or PID>."}

    store = _WATCHERS if watchers is None else watchers
    poll = max(0.02, float(poll_sec or 3.0))
    timeout = max(1.0, min(float(timeout_sec or 3600.0), 86400.0))
    wid = f"w-{uuid.uuid4().hex[:6]}"
    lbl = str(label or (f"Process {targ} finished" if kind_norm == "process" else f"Download finished{': ' + targ if targ else ''}")).strip()[:120]

    if kind_norm == "process":
        probe = check_fn or (lambda: _process_running(targ))
        if not probe():
            return {"status": "not_running", "kind": "process", "target": targ,
                    "note": f"Process '{targ}' is not currently running."}
    else:
        probe = check_fn or (lambda: _scan_download_state(targ, downloads_dir))
        initial = probe()
        initial_partials = set(initial.get("partials") or [])
        initial_files = dict(initial.get("files") or {})

    stop_ev = threading.Event()
    rec: dict[str, Any] = {
        "id": wid,
        "kind": kind_norm,
        "target": targ,
        "label": lbl,
        "started_at": time.time(),
        "timeout_sec": timeout,
        "fired": False,
        "stop_event": stop_ev,
    }

    def _run() -> None:
        deadline = time.monotonic() + timeout
        had_partial = kind_norm == "download" and bool(initial_partials)
        prev_new: dict[str, int] = {}
        while not stop_ev.is_set() and time.monotonic() < deadline:
            if stop_ev.wait(poll):
                return
            try:
                if kind_norm == "process":
                    if not probe():
                        rec["fired"] = True
                        if on_done:
                            on_done(lbl)
                        return
                else:
                    cur = probe()
                    cur_partials = set(cur.get("partials") or [])
                    cur_files = dict(cur.get("files") or {})
                    if cur_partials:
                        had_partial = True
                    elif had_partial:
                        rec["fired"] = True
                        if on_done:
                            on_done(lbl)
                        return
                    new_names = {k: v for k, v in cur_files.items() if k not in initial_files}
                    if any(v > 0 and prev_new.get(k) == v for k, v in new_names.items()):
                        rec["fired"] = True
                        if on_done:
                            on_done(lbl)
                        return
                    prev_new = new_names
            except Exception:
                pass

    with _WATCH_LOCK:
        store[wid] = rec
    th = threading.Thread(target=_run, daemon=True, name=f"hark-watch-{wid}")
    th.start()
    return {"status": "watching", "id": wid, "kind": kind_norm, "target": targ, "label": lbl}


def list_watchers(watchers: Optional[dict[str, dict[str, Any]]] = None) -> list[dict[str, Any]]:
    store = _WATCHERS if watchers is None else watchers
    now = time.time()
    with _WATCH_LOCK:
        for wid in [k for k, v in store.items() if v.get("fired") and now - float(v.get("started_at") or now) > 300]:
            store.pop(wid, None)
        return [
            {
                "id": wid,
                "kind": r["kind"],
                "target": r["target"],
                "label": r["label"],
                "fired": bool(r["fired"]),
                "elapsed_sec": max(0, round(now - float(r["started_at"]))),
            }
            for wid, r in store.items()
        ]


def cancel_watcher(watch_id: str, watchers: Optional[dict[str, dict[str, Any]]] = None) -> Optional[dict[str, Any]]:
    store = _WATCHERS if watchers is None else watchers
    with _WATCH_LOCK:
        rec = store.pop(str(watch_id or "").strip(), None)
    if not rec:
        return None
    ev = rec.get("stop_event")
    if isinstance(ev, threading.Event):
        ev.set()
    return {"status": "cancelled", "id": rec["id"], "label": rec["label"]}
