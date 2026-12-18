#![allow(dead_code)]
pub(super) const POINT_CLICK_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkPoint {
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int X, int Y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int dx, int dy, int data, UIntPtr extra);
}
"@
$btn = ([string]$cfg.button).ToLower()
if ($btn -eq 'right') { $down = [uint32]0x0008; $up = [uint32]0x0010 }
elseif ($btn -eq 'middle') { $down = [uint32]0x0020; $up = [uint32]0x0040 }
else { $btn = 'left'; $down = [uint32]0x0002; $up = [uint32]0x0004 }
$count = [int]$cfg.clicks
if ($count -lt 1) { $count = 1 }
if ($count -gt 3) { $count = 3 }
[HarkPoint]::SetCursorPos([int]$cfg.x, [int]$cfg.y) | Out-Null
for ($i = 0; $i -lt $count; $i++) {
  [HarkPoint]::mouse_event($down, 0, 0, 0, [UIntPtr]::Zero)
  [HarkPoint]::mouse_event($up, 0, 0, 0, [UIntPtr]::Zero)
}
@{ status = 'clicked'; x = [int]$cfg.x; y = [int]$cfg.y; button = $btn; clicks = $count } | ConvertTo-Json -Compress
"#;

/// Verbatim copy of hark/tools/desktop_input.py `_CLICK_PS`: resolve a visible control in
/// the focused window by accessible name/role and invoke it (or click its bounds).
pub(super) const CLICK_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkInput {
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int X, int Y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int dx, int dy, int data, UIntPtr extra);
}
"@
if ($cfg.x -ne $null -and $cfg.y -ne $null) {
  [HarkInput]::SetCursorPos([int]$cfg.x, [int]$cfg.y) | Out-Null
  [HarkInput]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero)
  [HarkInput]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero)
  @{ status = 'clicked'; via = 'point'; x = [int]$cfg.x; y = [int]$cfg.y } | ConvertTo-Json -Compress
  exit 0
}
$hwnd = [HarkInput]::GetForegroundWindow()
if ($hwnd -eq [IntPtr]::Zero) { @{ error = 'no foreground window' } | ConvertTo-Json -Compress; exit 0 }
$root = [System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
if ($null -eq $root) { @{ error = 'window has no accessibility tree' } | ConvertTo-Json -Compress; exit 0 }
$all = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
$want = [string]$cfg.name
$wantRole = [string]$cfg.role
$found = New-Object System.Collections.Generic.List[object]
$exact = New-Object System.Collections.Generic.List[object]
$prefix = New-Object System.Collections.Generic.List[object]
$loose = New-Object System.Collections.Generic.List[object]
foreach ($el in $all) {
  try {
    $cur = $el.Current
    if ($cur.IsOffscreen -or $cur.IsPassword) { continue }
    $role = $cur.ControlType.ProgrammaticName -replace '^ControlType\.',''
    $nm = [string]$cur.Name
    if ([string]::IsNullOrWhiteSpace($nm)) { continue }
    if ($wantRole -and $role -ne $wantRole) { continue }
    if (-not $want) { $loose.Add($el); continue }
    $nm = $nm.Trim()
    if ([string]::Equals($nm, $want, [StringComparison]::OrdinalIgnoreCase)) { $exact.Add($el) }
    elseif ($nm.StartsWith($want, [StringComparison]::OrdinalIgnoreCase)) { $prefix.Add($el) }
    elseif ($nm.IndexOf($want, [StringComparison]::OrdinalIgnoreCase) -ge 0) { $loose.Add($el) }
  } catch {}
}
# Exact label first, then prefix, then a loose substring: "File" must not resolve to "Profiles".
foreach ($bucket in @($exact, $prefix, $loose)) {
  foreach ($el in $bucket) { $found.Add($el) }
}
if ($found.Count -eq 0) {
  @{ error = "no visible control matched name='$want' role='$wantRole'"; matched = 0 } | ConvertTo-Json -Compress
  exit 0
}
$idx = [int]$cfg.index
if ($idx -lt 0 -or $idx -ge $found.Count) { $idx = 0 }
$target = $found[$idx]
# Read identity before acting: Invoke() often destroys the element, so reading after gives ''.
$cur = $target.Current
$hitName = [string]$cur.Name
$hitRole = $cur.ControlType.ProgrammaticName -replace '^ControlType\.',''
$via = ''
try {
  $pat = $target.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern)
  $pat.Invoke()
  $via = 'invoke'
} catch {
  try {
    $sel = $target.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern)
    $sel.Select()
    $via = 'select'
  } catch {
    $r = $cur.BoundingRectangle
    if ($r.IsEmpty -or $r.Width -le 0 -or $r.Height -le 0) {
      @{ error = 'control has no invoke pattern and no clickable bounds' } | ConvertTo-Json -Compress
      exit 0
    }
    $cx = [int]($r.X + $r.Width / 2)
    $cy = [int]($r.Y + $r.Height / 2)
    [HarkInput]::SetCursorPos($cx, $cy) | Out-Null
    [HarkInput]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero)
    [HarkInput]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero)
    $via = 'mouse'
  }
}
@{ status = 'clicked'; via = $via; name = $hitName; role = $hitRole; matched = $found.Count } | ConvertTo-Json -Compress
"#;

/// Verbatim copy of hark/tools/desktop_input.py `_SCROLL_PS`.
pub(super) const SCROLL_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkWheel {
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int X, int Y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int dx, int dy, int data, UIntPtr extra);
}
"@
if ($cfg.x -ne $null -and $cfg.y -ne $null) { [HarkWheel]::SetCursorPos([int]$cfg.x, [int]$cfg.y) | Out-Null }
$dir = ([string]$cfg.direction).ToLower()
$notches = [int]$cfg.amount
if ($notches -lt 1) { $notches = 3 }
if ($notches -gt 50) { $notches = 50 }
if ($dir -eq 'up') { $data = 120 * $notches }
elseif ($dir -eq 'down') { $data = -120 * $notches }
elseif ($dir -eq 'left') { $data = 120 * $notches }
elseif ($dir -eq 'right') { $data = -120 * $notches }
else { @{ error = "direction must be up, down, left, or right" } | ConvertTo-Json -Compress; exit 0 }
$flag = 0x0800
if ($dir -eq 'left' -or $dir -eq 'right') { $flag = 0x01000 }
[HarkWheel]::mouse_event($flag, 0, 0, $data, [UIntPtr]::Zero)
@{ status = 'scrolled'; direction = $dir; amount = $notches } | ConvertTo-Json -Compress
"#;

/// Left-button drag from (x1,y1) to (x2,y2) in 10 interpolated steps (desktop.desktop_drag).
pub(super) const DRAG_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkDrag {
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int X, int Y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int dx, int dy, int data, UIntPtr extra);
}
"@
$x1 = [double]$cfg.x1; $y1 = [double]$cfg.y1; $x2 = [double]$cfg.x2; $y2 = [double]$cfg.y2
[HarkDrag]::SetCursorPos([int]$x1, [int]$y1) | Out-Null
[HarkDrag]::mouse_event([uint32]0x0002, 0, 0, 0, [UIntPtr]::Zero)
$n = 10
for ($i = 1; $i -le $n; $i++) {
  $nx = [int][Math]::Round($x1 + ($x2 - $x1) * ($i / $n))
  $ny = [int][Math]::Round($y1 + ($y2 - $y1) * ($i / $n))
  [HarkDrag]::SetCursorPos($nx, $ny) | Out-Null
  Start-Sleep -Milliseconds 12
}
[HarkDrag]::mouse_event([uint32]0x0004, 0, 0, 0, [UIntPtr]::Zero)
@{ status = 'dragged'; from = @([int]$cfg.x1, [int]$cfg.y1); to = @([int]$cfg.x2, [int]$cfg.y2) } | ConvertTo-Json -Compress
"#;

/// Clipboard-preserving Unicode paste (desktop.desktop_type): save the clipboard text,
/// set it to the payload, send ctrl+v, wait 80 ms, restore the clipboard.
pub(super) const TYPE_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkKeys {
  [DllImport("user32.dll")] public static extern void keybd_event(byte bVk, byte bScan, uint dwFlags, UIntPtr dwExtraInfo);
}
"@
$payload = [string]$cfg.text
$saved = $null
$got = $false
for ($i = 0; $i -lt 5; $i++) {
  try { $saved = [System.Windows.Forms.Clipboard]::GetText(); $got = $true; break } catch { if ($i -lt 4) { Start-Sleep -Milliseconds 25 } }
}
if (-not $got) { @{ error = 'Could not open Windows clipboard.' } | ConvertTo-Json -Compress; exit 0 }
$set = $false
for ($i = 0; $i -lt 5; $i++) {
  try {
    if ($payload -eq '') { [System.Windows.Forms.Clipboard]::Clear() } else { [System.Windows.Forms.Clipboard]::SetText($payload) }
    $set = $true
    break
  } catch { if ($i -lt 4) { Start-Sleep -Milliseconds 25 } }
}
if (-not $set) { @{ error = 'Could not open Windows clipboard.' } | ConvertTo-Json -Compress; exit 0 }
try {
  [HarkKeys]::keybd_event(0x11, 0, 0, [UIntPtr]::Zero)
  [HarkKeys]::keybd_event(0x56, 0, 0, [UIntPtr]::Zero)
  [HarkKeys]::keybd_event(0x56, 0, 2, [UIntPtr]::Zero)
  [HarkKeys]::keybd_event(0x11, 0, 2, [UIntPtr]::Zero)
  Start-Sleep -Milliseconds 80
} finally {
  if ($saved -ne $null) {
    try {
      if ($saved -eq '') { [System.Windows.Forms.Clipboard]::Clear() } else { [System.Windows.Forms.Clipboard]::SetText($saved) }
    } catch {}
  }
}
@{ status = 'typed'; clipboard_restored = ($saved -ne $null) } | ConvertTo-Json -Compress
"#;

/// Set the clipboard to a payload (win_system copy op).
pub(super) const COPY_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type -AssemblyName System.Windows.Forms
$payload = [string]$cfg.text
$ok = $false
for ($i = 0; $i -lt 5; $i++) {
  try {
    if ($payload -eq '') { [System.Windows.Forms.Clipboard]::Clear() } else { [System.Windows.Forms.Clipboard]::SetText($payload) }
    $ok = $true
    break
  } catch { if ($i -lt 4) { Start-Sleep -Milliseconds 25 } }
}
@{ ok = $ok } | ConvertTo-Json -Compress
"#;

/// keybd_event sender for both `hotkey` (down in order, up in reverse) and `media`
/// (repeat press+release), mirroring desktop.desktop_hotkey / desktop_launcher._send_media_key.
pub(super) const KEY_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkKeySend {
  [DllImport("user32.dll")] public static extern void keybd_event(byte bVk, byte bScan, uint dwFlags, UIntPtr dwExtraInfo);
}
"@
$codes = @($cfg.vk_codes | ForEach-Object { [int]$_ })
$mode = [string]$cfg.mode
$repeat = [int]$cfg.repeat
if ($repeat -lt 1) { $repeat = 1 }
if ($mode -eq 'media') {
  for ($i = 0; $i -lt $repeat; $i++) {
    foreach ($vk in $codes) { [HarkKeySend]::keybd_event([byte]$vk, 0, 0, [UIntPtr]::Zero) }
    foreach ($vk in $codes) { [HarkKeySend]::keybd_event([byte]$vk, 0, 2, [UIntPtr]::Zero) }
  }
} else {
  foreach ($vk in $codes) { [HarkKeySend]::keybd_event([byte]$vk, 0, 0, [UIntPtr]::Zero) }
  [array]::Reverse($codes)
  foreach ($vk in $codes) { [HarkKeySend]::keybd_event([byte]$vk, 0, 2, [UIntPtr]::Zero) }
}
@{ status = 'sent' } | ConvertTo-Json -Compress
"#;

/// Visible top-level windows with process image name (desktop.list_windows +
/// win_windows._proc_name_by_pid), fields `hwnd,title,pid,process,rect`.
pub(super) const LIST_WINDOWS_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
$includeEmpty = [bool]$cfg.include_empty
Add-Type @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class HarkWinScan {
  public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc cb, IntPtr lParam);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextLengthW(IntPtr hWnd);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr hWnd, StringBuilder sb, int max);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT r);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
  [DllImport("kernel32.dll")] public static extern IntPtr OpenProcess(uint access, bool inherit, uint pid);
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] public static extern bool QueryFullProcessImageNameW(IntPtr h, uint flags, StringBuilder sb, ref uint size);
  [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
  public static string ProcName(uint pid) {
    IntPtr h = OpenProcess(0x1000, false, pid);
    if (h == IntPtr.Zero) return "";
    try {
      var sb = new StringBuilder(512);
      uint size = 512;
      if (QueryFullProcessImageNameW(h, 0, sb, ref size)) {
        string p = sb.ToString();
        int i = p.LastIndexOf('\\');
        return i >= 0 ? p.Substring(i + 1) : p;
      }
      return "";
    } finally { CloseHandle(h); }
  }
  public static List<string> List(bool includeEmpty) {
    var rows = new List<string>();
    EnumWindows(delegate(IntPtr hWnd, IntPtr lParam) {
      if (!IsWindowVisible(hWnd)) return true;
      int n = GetWindowTextLengthW(hWnd);
      if (n <= 0 && !includeEmpty) return true;
      var sb = new StringBuilder(n + 1);
      if (n > 0) GetWindowTextW(hWnd, sb, n + 1);
      string title = sb.ToString().Trim();
      if (title.Length == 0 && !includeEmpty) return true;
      RECT r;
      GetWindowRect(hWnd, out r);
      uint pid;
      GetWindowThreadProcessId(hWnd, out pid);
      rows.Add(hWnd.ToInt64().ToString() + "\t" + pid.ToString() + "\t" + ProcName(pid) + "\t" + r.Left.ToString() + "\t" + r.Top.ToString() + "\t" + r.Right.ToString() + "\t" + r.Bottom.ToString() + "\t" + title);
      return true;
    }, IntPtr.Zero);
    return rows;
  }
}
"@
$rows = [HarkWinScan]::List($includeEmpty)
$out = New-Object System.Collections.Generic.List[object]
foreach ($line in $rows) {
  $parts = $line -split "`t", 8
  $out.Add([pscustomobject]@{ hwnd = [long]$parts[0]; title = $parts[7]; pid = [int]$parts[1]; process = $parts[2]; rect = @([int]$parts[3], [int]$parts[4], [int]$parts[5], [int]$parts[6]) })
}
@{ windows = @($out.ToArray()); count = $out.Count } | ConvertTo-Json -Compress -Depth 4
"#;

/// Foreground window with process image name (vision.get_active_window_info shape).
pub(super) const ACTIVE_WINDOW_PS: &str = r#"
param([string]$ArgFile)
Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class HarkActFore {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextLengthW(IntPtr hWnd);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr hWnd, StringBuilder sb, int max);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT r);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
  [DllImport("kernel32.dll")] public static extern IntPtr OpenProcess(uint access, bool inherit, uint pid);
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] public static extern bool QueryFullProcessImageNameW(IntPtr h, uint flags, StringBuilder sb, ref uint size);
  [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
  public static string ProcName(uint pid) {
    IntPtr h = OpenProcess(0x1000, false, pid);
    if (h == IntPtr.Zero) return "";
    try {
      var sb = new StringBuilder(512);
      uint size = 512;
      if (QueryFullProcessImageNameW(h, 0, sb, ref size)) {
        string p = sb.ToString();
        int i = p.LastIndexOf('\\');
        return i >= 0 ? p.Substring(i + 1) : p;
      }
      return "";
    } finally { CloseHandle(h); }
  }
  public static string[] Active() {
    IntPtr hwnd = GetForegroundWindow();
    if (hwnd == IntPtr.Zero) return new string[] { "0", "", "", "0", "0", "0", "0" };
    int n = GetWindowTextLengthW(hwnd);
    var sb = new StringBuilder(n + 1);
    if (n > 0) GetWindowTextW(hwnd, sb, n + 1);
    RECT r;
    GetWindowRect(hwnd, out r);
    uint pid;
    GetWindowThreadProcessId(hwnd, out pid);
    return new string[] { hwnd.ToInt64().ToString(), sb.ToString().Trim(), ProcName(pid), r.Left.ToString(), r.Top.ToString(), r.Right.ToString(), r.Bottom.ToString() };
  }
}
"@
$r = [HarkActFore]::Active()
@{ hwnd = [long]$r[0]; title = $r[1]; process = $r[2]; rect = @([int]$r[3], [int]$r[4], [int]$r[5], [int]$r[6]) } | ConvertTo-Json -Compress
"#;

/// Bring a window to the foreground (desktop.focus_window): restore if iconic, then
/// SetForegroundWindow.
pub(super) const FOCUS_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkFocus {
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
  public static bool Focus(long h) {
    IntPtr hwnd = new IntPtr(h);
    if (IsIconic(hwnd)) ShowWindow(hwnd, 9);
    return SetForegroundWindow(hwnd);
  }
}
"@
$ok = [HarkFocus]::Focus([long]$cfg.hwnd)
@{ ok = [bool]$ok } | ConvertTo-Json -Compress
"#;

/// Window ops (win_windows.manage_window): move/max/min/restore/pin/unpin/close/opacity.
pub(super) const WINOP_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkWinOp {
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
  [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr hWnd, int X, int Y, int W, int H, bool repaint);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hWnd, IntPtr after, int X, int Y, int cx, int cy, uint flags);
  [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr hWnd, uint msg, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern int GetWindowLongW(IntPtr hWnd, int idx);
  [DllImport("user32.dll")] public static extern int SetWindowLongW(IntPtr hWnd, int idx, int val);
  [DllImport("user32.dll")] public static extern bool SetLayeredWindowAttributes(IntPtr hWnd, uint key, byte alpha, uint flags);
  public static bool Do(string op, long h, int x, int y, int w, int hh, int alpha) {
    IntPtr hwnd = new IntPtr(h);
    switch (op) {
      case "max": return ShowWindow(hwnd, 3);
      case "min": return ShowWindow(hwnd, 6);
      case "restore": return ShowWindow(hwnd, 9);
      case "move": ShowWindow(hwnd, 9); return MoveWindow(hwnd, x, y, w, hh, true);
      case "pin": return SetWindowPos(hwnd, new IntPtr(-1), 0, 0, 0, 0, 0x0003);
      case "unpin": return SetWindowPos(hwnd, new IntPtr(-2), 0, 0, 0, 0, 0x0003);
      case "close": return PostMessageW(hwnd, 0x0010, IntPtr.Zero, IntPtr.Zero);
      case "opacity": {
        int ex = GetWindowLongW(hwnd, -20);
        SetWindowLongW(hwnd, -20, ex | 0x00080000);
        return SetLayeredWindowAttributes(hwnd, 0, (byte)alpha, 0x00000002);
      }
    }
    return false;
  }
}
"@
$r = [HarkWinOp]::Do([string]$cfg.op, [long]$cfg.hwnd, [int]$cfg.x, [int]$cfg.y, [int]$cfg.w, [int]$cfg.h, [int]$cfg.alpha)
@{ ok = [bool]$r } | ConvertTo-Json -Compress
"#;

/// Active display monitors (win_windows.list_monitors).
pub(super) const MONITORS_PS: &str = r#"
param([string]$ArgFile)
Add-Type @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class HarkMonitors {
  public delegate bool EnumProc(IntPtr hmon, IntPtr hdc, IntPtr rect, IntPtr data);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
  [StructLayout(LayoutKind.Sequential)] public struct MONITORINFO { public int cbSize; public RECT rcMonitor; public RECT rcWork; public uint dwFlags; }
  [DllImport("user32.dll")] public static extern bool EnumDisplayMonitors(IntPtr hdc, IntPtr clip, EnumProc cb, IntPtr data);
  [DllImport("user32.dll")] public static extern bool GetMonitorInfoW(IntPtr hmon, ref MONITORINFO mi);
  public static List<int[]> All() {
    var rows = new List<int[]>();
    EnumDisplayMonitors(IntPtr.Zero, IntPtr.Zero, delegate(IntPtr hmon, IntPtr hdc, IntPtr rect, IntPtr d) {
      MONITORINFO mi = new MONITORINFO();
      mi.cbSize = Marshal.SizeOf(typeof(MONITORINFO));
      if (GetMonitorInfoW(hmon, ref mi)) {
        rows.Add(new int[] { (mi.dwFlags & 1) != 0 ? 1 : 0, mi.rcMonitor.Left, mi.rcMonitor.Top, mi.rcMonitor.Right, mi.rcMonitor.Bottom, mi.rcWork.Left, mi.rcWork.Top, mi.rcWork.Right, mi.rcWork.Bottom });
      }
      return true;
    }, IntPtr.Zero);
    return rows;
  }
}
"@
$rows = [HarkMonitors]::All()
$out = New-Object System.Collections.Generic.List[object]
foreach ($r in $rows) {
  $out.Add([pscustomobject]@{ primary = ($r[0] -eq 1); bounds = @([int]$r[1], [int]$r[2], [int]$r[3], [int]$r[4]); work = @([int]$r[5], [int]$r[6], [int]$r[7], [int]$r[8]); width = [int]($r[3] - $r[1]); height = [int]($r[4] - $r[2]) })
}
@{ monitors = @($out.ToArray()) } | ConvertTo-Json -Compress -Depth 5
"#;

/// Core Audio master / per-app volume and mute (win_system._CORE_AUDIO_CS verbatim).
pub(super) const AUDIO_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type -TypeDefinition @"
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
"@
$app = [string]$cfg.app
if ($app -ne '') { $r = [HarkAudio]::AppOp($app, [int]$cfg.pct, [int]$cfg.mute_mode) }
else { $r = [HarkAudio]::MasterOp([int]$cfg.pct, [int]$cfg.mute_mode) }
@{ out = $r } | ConvertTo-Json -Compress
"#;

/// Brightness via WMI (win_system.os_control brightness); pct < 0 reads the current level.
pub(super) const BRIGHTNESS_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
$pct = [int]$cfg.pct
if ($pct -lt 0) {
  $b = Get-WmiObject -Namespace root/WMI -Class WmiMonitorBrightness -ErrorAction Stop
  $cur = [int]($b | Select-Object -First 1).CurrentBrightness
  @{ brightness = $cur } | ConvertTo-Json -Compress
} else {
  $m = Get-WmiObject -Namespace root/WMI -Class WmiMonitorBrightnessMethods -ErrorAction Stop
  foreach ($i in $m) { $i.WmiSetBrightness(1, $pct) | Out-Null }
  @{ brightness = $pct } | ConvertTo-Json -Compress
}
"#;

/// Registry toggle (win_system._registry_toggle): HKCU DWORD value(s), active_is_zero=true.
pub(super) const REGISTRY_TOGGLE_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
$subkey = [string]$cfg.subkey
$want = [string]$cfg.want
$names = @($cfg.names)
$activeIsZero = [bool]$cfg.active_is_zero
if ([string]::IsNullOrWhiteSpace($subkey) -or $names.Count -eq 0) { @{ ok = $false; message = 'Registry path and value names are required.' } | ConvertTo-Json -Compress; exit 0 }
try {
  $full = "HKCU:\" + $subkey
  if (-not (Test-Path -Path $full)) { New-Item -Path $full -Force | Out-Null }
  $curOn = $false
  try {
    $curRaw = (Get-ItemProperty -Path $full -Name $names[0] -ErrorAction Stop).($names[0])
    $curInt = [int]$curRaw
    if ($activeIsZero) { $curOn = ($curInt -eq 0) } else { $curOn = ($curInt -ne 0) }
  } catch { $curOn = $false }
  if ($want -eq 'on') { $nextOn = $true }
  elseif ($want -eq 'off') { $nextOn = $false }
  else { $nextOn = -not $curOn }
  if ($activeIsZero) { if ($nextOn) { $regVal = 0 } else { $regVal = 1 } }
  else { if ($nextOn) { $regVal = 1 } else { $regVal = 0 } }
  foreach ($n in $names) { Set-ItemProperty -Path $full -Name $n -Value $regVal -Type DWord }
  @{ ok = $true; next_on = [bool]$nextOn } | ConvertTo-Json -Compress
} catch {
  @{ ok = $false; message = $_.Exception.Message } | ConvertTo-Json -Compress
}
"#;

/// Lock workstation / sleep (win_system.os_control lock|sleep).
pub(super) const LOCK_SLEEP_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkPowerOp {
  [DllImport("user32.dll")] public static extern bool LockWorkStation();
  [DllImport("powrprof.dll")] public static extern bool SetSuspendState(bool hibernate, bool forceCritical, bool disableWakeEvent);
  public static bool Do(string op) {
    if (op == "lock") return LockWorkStation();
    return SetSuspendState(false, false, false);
  }
}
"@
$r = [HarkPowerOp]::Do([string]$cfg.op)
@{ ok = [bool]$r } | ConvertTo-Json -Compress
"#;

/// Balloon notification (win_system.os_control notify).
pub(super) const NOTIFY_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type -AssemblyName System.Windows.Forms,System.Drawing
$n = New-Object System.Windows.Forms.NotifyIcon
$n.Icon = [System.Drawing.SystemIcons]::Information
$n.Visible = $true
$n.ShowBalloonTip(4000, [string]$cfg.title, [string]$cfg.message, [System.Windows.Forms.ToolTipIcon]::Info)
Start-Sleep -Milliseconds 300
$n.Dispose()
@{ ok = $true } | ConvertTo-Json -Compress
"#;

/// Battery / AC status (win_system._get_battery_status via GetSystemPowerStatus).
pub(super) const BATTERY_PS: &str = r#"
param([string]$ArgFile)
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkPowerStatus {
  [StructLayout(LayoutKind.Sequential)] public struct SPS { public byte ACLineStatus; public byte BatteryFlag; public byte BatteryLifePercent; public byte SystemStatusFlag; public uint BatteryLifeTime; public uint BatteryFullLifeTime; }
  [DllImport("kernel32.dll")] public static extern bool GetSystemPowerStatus(out SPS s);
  public static int[] Get() {
    SPS s;
    if (!GetSystemPowerStatus(out s)) return null;
    return new int[] { (int)s.ACLineStatus, (int)s.BatteryFlag, (int)s.BatteryLifePercent };
  }
}
"@
$r = [HarkPowerStatus]::Get()
if ($null -eq $r) { @{ error = 'GetSystemPowerStatus failed.' } | ConvertTo-Json -Compress; exit 0 }
@{ ac = [int]$r[0]; flag = [int]$r[1]; pct = [int]$r[2] } | ConvertTo-Json -Compress
"#;

/// ShellExecute-style launcher (os.startfile / webbrowser.open / subprocess.Popen).
pub(super) const LAUNCH_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Start-Process -FilePath ([string]$cfg.target)
@{ ok = $true } | ConvertTo-Json -Compress
"#;

