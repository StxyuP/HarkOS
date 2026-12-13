"""Native Windows System Tray Icon, Single-Instance Mutex, and Auto-Start Helpers (0 third-party deps)."""

from __future__ import annotations

import ctypes
from ctypes import wintypes
import os
from pathlib import Path
import sys
import threading
from typing import Any, Callable, Optional

_IS_WIN = os.name == "nt"
_ERROR_ALREADY_EXISTS = 183

AUTOSTART_REG_PATH = r"Software\Microsoft\Windows\CurrentVersion\Run"
AUTOSTART_VALUE_NAME = "HarkOS"


class SingleInstanceLock:
    """Process-wide single-instance guard backed by Win32 CreateMutexW."""

    def __init__(self, name: str = "Local\\HarkOS_Standalone_Instance") -> None:
        self.name = str(name or "Local\\HarkOS_Standalone_Instance")
        self._handle: Any = None
        self._acquired = False

    def acquire(self) -> bool:
        if not _IS_WIN:
            self._acquired = True
            return True
        k32 = ctypes.WinDLL("kernel32", use_last_error=True)
        k32.CreateMutexW.argtypes = [wintypes.LPVOID, wintypes.BOOL, wintypes.LPCWSTR]
        k32.CreateMutexW.restype = wintypes.HANDLE
        k32.CloseHandle.argtypes = [wintypes.HANDLE]
        handle = k32.CreateMutexW(None, False, self.name)
        err = ctypes.get_last_error()
        if not handle:
            return False
        if err == _ERROR_ALREADY_EXISTS:
            k32.CloseHandle(handle)
            return False
        self._handle = handle
        self._acquired = True
        return True

    def release(self) -> None:
        if _IS_WIN and self._handle:
            try:
                ctypes.windll.kernel32.CloseHandle(self._handle)
            except Exception:
                pass
        self._handle = None
        self._acquired = False

    @property
    def acquired(self) -> bool:
        return self._acquired


def default_autostart_command(project_root: Optional[Path] = None) -> str:
    """Build the silent pythonw.exe startup command for hark_tray.pyw."""
    root = Path(project_root) if project_root is not None else Path(__file__).resolve().parent.parent
    entry = root / "hark_tray.pyw"
    exe = Path(sys.executable)
    pythonw = exe.with_name("pythonw.exe")
    launcher = str(pythonw if pythonw.is_file() else exe)
    return f'"{launcher}" "{entry}"'


def get_autostart(*, reg_mod: Any = None, name: str = AUTOSTART_VALUE_NAME) -> bool:
    if not _IS_WIN and reg_mod is None:
        return False
    if reg_mod is None:
        import winreg as reg_mod  # type: ignore
    try:
        with reg_mod.OpenKey(reg_mod.HKEY_CURRENT_USER, AUTOSTART_REG_PATH, 0, reg_mod.KEY_READ) as key:
            val, _ = reg_mod.QueryValueEx(key, name)
            return bool(str(val or "").strip())
    except FileNotFoundError:
        return False
    except OSError:
        return False


def set_autostart(
    enabled: bool,
    *,
    command: Optional[str] = None,
    reg_mod: Any = None,
    name: str = AUTOSTART_VALUE_NAME,
) -> dict[str, Any]:
    if not _IS_WIN and reg_mod is None:
        return {"error": "Windows auto-start is only available on Windows."}
    if reg_mod is None:
        import winreg as reg_mod  # type: ignore
    try:
        if enabled:
            cmd = str(command or default_autostart_command()).strip()
            with reg_mod.CreateKey(reg_mod.HKEY_CURRENT_USER, AUTOSTART_REG_PATH) as key:
                reg_mod.SetValueEx(key, name, 0, reg_mod.REG_SZ, cmd)
            return {"status": "ok", "enabled": True, "command": cmd}
        with reg_mod.OpenKey(reg_mod.HKEY_CURRENT_USER, AUTOSTART_REG_PATH, 0, reg_mod.KEY_SET_VALUE) as key:
            try:
                reg_mod.DeleteValue(key, name)
            except FileNotFoundError:
                pass
        return {"status": "ok", "enabled": False}
    except OSError as exc:
        return {"error": str(exc)}


# ── Win32 Shell_NotifyIconW Tray Icon ───────────────────────────────────────────────────────────

_WM_DESTROY = 0x0002
_WM_COMMAND = 0x0111
_WM_APP = 0x8000
_WM_TRAYICON = _WM_APP + 1
_WM_LBUTTONUP = 0x0202
_WM_LBUTTONDBLCLK = 0x0203
_WM_RBUTTONUP = 0x0205

_NIM_ADD = 0x00000000
_NIM_DELETE = 0x00000002
_NIF_MESSAGE = 0x00000001
_NIF_ICON = 0x00000002
_NIF_TIP = 0x00000004

_MF_STRING = 0x00000000
_MF_CHECKED = 0x00000008
_MF_SEPARATOR = 0x00000800
_TPM_BOTTOMALIGN = 0x0020
_TPM_LEFTALIGN = 0x0000
_IDI_APPLICATION = 32512

_ID_HUD = 1001
_ID_CONSOLE = 1002
_ID_ORB = 1003
_ID_AUTOSTART = 1004
_ID_QUIT = 1099


class WindowsTrayIcon:
    """Zero-dependency Windows notification-area icon with live popup menu."""

    def __init__(
        self,
        *,
        on_toggle_hud: Optional[Callable[[], None]] = None,
        on_open_console: Optional[Callable[[], None]] = None,
        on_toggle_orb: Optional[Callable[[], None]] = None,
        on_quit: Optional[Callable[[], None]] = None,
        tooltip: str = "HarkOS — Voice & PC Assistant",
    ) -> None:
        self.on_toggle_hud = on_toggle_hud
        self.on_open_console = on_open_console
        self.on_toggle_orb = on_toggle_orb
        self.on_quit = on_quit
        self.tooltip = str(tooltip or "HarkOS")[:127]
        self._lock = threading.Lock()
        self._thread: Optional[threading.Thread] = None
        self._hwnd: int = 0
        self._ready = threading.Event()
        self._running = False

    def start(self) -> bool:
        if not _IS_WIN:
            return False
        with self._lock:
            if self._running:
                return True
            self._ready.clear()
            self._thread = threading.Thread(target=self._loop, name="hark-tray", daemon=True)
            self._thread.start()
        return self._ready.wait(timeout=3.0) and self._running

    def stop(self) -> None:
        hwnd = self._hwnd
        if _IS_WIN and hwnd:
            try:
                ctypes.windll.user32.PostMessageW(hwnd, _WM_DESTROY, 0, 0)
            except Exception:
                pass
        with self._lock:
            self._running = False

    def is_running(self) -> bool:
        with self._lock:
            return self._running

    def handle_menu_command(self, cmd_id: int) -> None:
        """Dispatch a menu command ID cleanly on daemon threads."""
        cb_map: dict[int, Optional[Callable[[], None]]] = {
            _ID_HUD: self.on_toggle_hud,
            _ID_CONSOLE: self.on_open_console,
            _ID_ORB: self.on_toggle_orb,
            _ID_QUIT: self.on_quit,
        }
        if cmd_id == _ID_AUTOSTART:
            threading.Thread(target=lambda: set_autostart(not get_autostart()), daemon=True).start()
            return
        cb = cb_map.get(int(cmd_id))
        if cb is not None:
            threading.Thread(target=cb, daemon=True).start()

    def _loop(self) -> None:
        u32 = ctypes.windll.user32
        k32 = ctypes.windll.kernel32
        s32 = ctypes.windll.shell32

        wndproc_t = ctypes.WINFUNCTYPE(ctypes.c_ssize_t, wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM)
        u32.DefWindowProcW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
        u32.DefWindowProcW.restype = ctypes.c_ssize_t

        class WNDCLASSEXW(ctypes.Structure):
            _fields_ = [
                ("cbSize", wintypes.UINT),
                ("style", wintypes.UINT),
                ("lpfnWndProc", wndproc_t),
                ("cbClsExtra", ctypes.c_int),
                ("cbWndExtra", ctypes.c_int),
                ("hInstance", wintypes.HINSTANCE),
                ("hIcon", wintypes.HICON),
                ("hCursor", wintypes.HANDLE),
                ("hbrBackground", wintypes.HBRUSH),
                ("lpszMenuName", wintypes.LPCWSTR),
                ("lpszClassName", wintypes.LPCWSTR),
                ("hIconSm", wintypes.HICON),
            ]

        class NOTIFYICONDATAW(ctypes.Structure):
            _fields_ = [
                ("cbSize", wintypes.DWORD),
                ("hWnd", wintypes.HWND),
                ("uID", wintypes.UINT),
                ("uFlags", wintypes.UINT),
                ("uCallbackMessage", wintypes.UINT),
                ("hIcon", wintypes.HICON),
                ("szTip", wintypes.WCHAR * 128),
            ]

        def _show_menu(hwnd: int) -> None:
            menu = u32.CreatePopupMenu()
            u32.AppendMenuW(menu, _MF_STRING, _ID_HUD, "Open Mini System HUD")
            u32.AppendMenuW(menu, _MF_STRING, _ID_CONSOLE, "Open Hark Console")
            u32.AppendMenuW(menu, _MF_STRING, _ID_ORB, "Toggle Floating Orb")
            auto_flags = _MF_STRING | (_MF_CHECKED if get_autostart() else 0)
            u32.AppendMenuW(menu, auto_flags, _ID_AUTOSTART, "Start with Windows")
            u32.AppendMenuW(menu, _MF_SEPARATOR, 0, None)
            u32.AppendMenuW(menu, _MF_STRING, _ID_QUIT, "Quit HarkOS")
            pt = wintypes.POINT()
            u32.GetCursorPos(ctypes.byref(pt))
            u32.SetForegroundWindow(hwnd)
            u32.TrackPopupMenu(menu, _TPM_LEFTALIGN | _TPM_BOTTOMALIGN, pt.x, pt.y, 0, hwnd, None)
            u32.PostMessageW(hwnd, 0, 0, 0)
            u32.DestroyMenu(menu)

        def _wndproc(hwnd: int, msg: int, wp: int, lp: int) -> int:
            if msg == _WM_TRAYICON:
                ev = lp & 0xFFFF
                if ev in (_WM_LBUTTONUP, _WM_LBUTTONDBLCLK):
                    self.handle_menu_command(_ID_HUD)
                elif ev == _WM_RBUTTONUP:
                    _show_menu(hwnd)
                return 0
            if msg == _WM_COMMAND:
                self.handle_menu_command(wp & 0xFFFF)
                return 0
            if msg == _WM_DESTROY:
                u32.PostQuitMessage(0)
                return 0
            return int(u32.DefWindowProcW(hwnd, msg, wp, lp))

        proc_ref = wndproc_t(_wndproc)
        hinst = k32.GetModuleHandleW(None)
        cls_name = f"HarkTrayWindow_{os.getpid()}"
        wc = WNDCLASSEXW()
        wc.cbSize = ctypes.sizeof(WNDCLASSEXW)
        wc.lpfnWndProc = proc_ref
        wc.hInstance = hinst
        wc.lpszClassName = cls_name
        u32.RegisterClassExW(ctypes.byref(wc))

        hwnd = u32.CreateWindowExW(0, cls_name, "HarkTray", 0, 0, 0, 0, 0, 0, 0, hinst, None)
        if not hwnd:
            self._ready.set()
            return
        self._hwnd = int(hwnd)

        hicon = u32.LoadIconW(0, _IDI_APPLICATION)
        nid = NOTIFYICONDATAW()
        nid.cbSize = ctypes.sizeof(NOTIFYICONDATAW)
        nid.hWnd = hwnd
        nid.uID = 1
        nid.uFlags = _NIF_MESSAGE | _NIF_ICON | _NIF_TIP
        nid.uCallbackMessage = _WM_TRAYICON
        nid.hIcon = hicon
        nid.szTip = self.tooltip
        s32.Shell_NotifyIconW(_NIM_ADD, ctypes.byref(nid))

        with self._lock:
            self._running = True
        self._ready.set()

        msg = wintypes.MSG()
        try:
            while u32.GetMessageW(ctypes.byref(msg), 0, 0, 0) > 0:
                u32.TranslateMessage(ctypes.byref(msg))
                u32.DispatchMessageW(ctypes.byref(msg))
        finally:
            s32.Shell_NotifyIconW(_NIM_DELETE, ctypes.byref(nid))
            u32.DestroyWindow(hwnd)
            u32.UnregisterClassW(cls_name, hinst)
            self._hwnd = 0
            with self._lock:
                self._running = False


__all__ = [
    "AUTOSTART_REG_PATH",
    "AUTOSTART_VALUE_NAME",
    "SingleInstanceLock",
    "WindowsTrayIcon",
    "default_autostart_command",
    "get_autostart",
    "set_autostart",
]
