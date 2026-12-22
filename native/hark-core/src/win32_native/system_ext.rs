//! Process termination, Wi-Fi info, known folders, and integrity level via native Win32 APIs.

use super::decode_utf16_z;

/// Terminates a process by PID or case-insensitive image name (`foo.exe`) using pure Win32
/// (`OpenProcess` + `TerminateProcess` + `CreateToolhelp32Snapshot`). Never spawns `taskkill`.
#[cfg(windows)]
pub fn terminate_process(target: &str, is_pid: bool) -> Result<usize, String> {
    const PROCESS_TERMINATE: u32 = 0x0001;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcessId() -> u32;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
        fn TerminateProcess(process: isize, exit_code: u32) -> i32;
        fn CloseHandle(handle: isize) -> i32;
        fn GetLastError() -> u32;
    }

    let my_pid = unsafe { GetCurrentProcessId() };
    if is_pid {
        let pid: u32 = target
            .trim()
            .parse()
            .map_err(|_| format!("Invalid PID: '{target}'"))?;
        if pid == 0 || pid == my_pid {
            return Err("Refused to terminate system idle or host process.".to_string());
        }
        let h = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
        if h == 0 {
            let err = unsafe { GetLastError() };
            return Err(format!("OpenProcess failed for PID {pid} (error {err})."));
        }
        let ok = unsafe { TerminateProcess(h, 1) };
        let err = if ok == 0 { unsafe { GetLastError() } } else { 0 };
        unsafe { CloseHandle(h) };
        if ok == 0 {
            return Err(format!("TerminateProcess failed for PID {pid} (error {err})."));
        }
        return Ok(1);
    }

    let want_im = {
        let lo = target.trim().to_ascii_lowercase();
        if lo.ends_with(".exe") {
            lo
        } else {
            format!("{lo}.exe")
        }
    };
    let mut killed = 0usize;
    let mut matched = 0usize;
    let mut last_err = 0u32;
    for (raw_name, pid) in enum_processes()? {
        if raw_name.to_ascii_lowercase() == want_im && pid != my_pid && pid != 0 {
            matched += 1;
            let h = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
            if h != 0 {
                let ok = unsafe { TerminateProcess(h, 1) };
                if ok != 0 {
                    killed += 1;
                } else {
                    last_err = unsafe { GetLastError() };
                }
                unsafe { CloseHandle(h) };
            } else {
                last_err = unsafe { GetLastError() };
            }
        }
    }
    if matched == 0 {
        return Err(format!("Process '{want_im}' not found."));
    }
    if killed == 0 {
        return Err(format!("Could not terminate '{want_im}' (error {last_err})."));
    }
    Ok(killed)
}

#[cfg(not(windows))]
pub fn terminate_process(_target: &str, _is_pid: bool) -> Result<usize, String> {
    Err("Native process termination is only available on Windows.".to_string())
}

/// Queries active Wi-Fi `(ssid, signal_pct_str)` via native `wlanapi.dll` (zero `netsh` spawn).
/// Returns `(String::new(), String::new())` cleanly when on Ethernet, disconnected, or Wi-Fi disabled.
#[cfg(windows)]
pub fn wifi_connection_info() -> (String, String) {
    use std::ffi::c_void;

    const WLAN_INTERFACE_STATE_CONNECTED: u32 = 1;
    const WLAN_INTF_OPCODE_CURRENT_CONNECTION: u32 = 7;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    struct WlanInterfaceInfo {
        guid: Guid,
        description: [u16; 256],
        state: u32,
    }

    #[repr(C)]
    struct WlanInterfaceInfoList {
        num_items: u32,
        index: u32,
        items: [WlanInterfaceInfo; 1],
    }

    #[repr(C)]
    struct Dot11Ssid {
        len: u32,
        ssid: [u8; 32],
    }

    #[repr(C)]
    struct WlanAssociationAttributes {
        dot11_ssid: Dot11Ssid,
        dot11_bss_type: u32,
        dot11_bssid: [u8; 6],
        _pad: [u8; 2],
        dot11_phy_type: u32,
        phy_index: u32,
        wlan_signal_quality: u32,
        rx_rate: u32,
        tx_rate: u32,
    }

    #[repr(C)]
    struct WlanConnectionAttributes {
        state: u32,
        connection_mode: u32,
        profile_name: [u16; 256],
        association: WlanAssociationAttributes,
    }

    #[link(name = "wlanapi")]
    unsafe extern "system" {
        fn WlanOpenHandle(
            client_version: u32,
            reserved: *mut c_void,
            negotiated_version: *mut u32,
            client_handle: *mut isize,
        ) -> u32;
        fn WlanCloseHandle(client_handle: isize, reserved: *mut c_void) -> u32;
        fn WlanEnumInterfaces(
            client_handle: isize,
            reserved: *mut c_void,
            interface_list: *mut *mut WlanInterfaceInfoList,
        ) -> u32;
        fn WlanQueryInterface(
            client_handle: isize,
            interface_guid: *const Guid,
            op_code: u32,
            reserved: *mut c_void,
            data_size: *mut u32,
            data: *mut *mut c_void,
            value_type: *mut u32,
        ) -> u32;
        fn WlanFreeMemory(memory: *mut c_void);
    }

    unsafe {
        let mut negotiated: u32 = 0;
        let mut handle: isize = 0;
        if WlanOpenHandle(2, std::ptr::null_mut(), &mut negotiated, &mut handle) != 0 || handle == 0 {
            return (String::new(), String::new());
        }
        let mut list_ptr: *mut WlanInterfaceInfoList = std::ptr::null_mut();
        let rc = WlanEnumInterfaces(handle, std::ptr::null_mut(), &mut list_ptr);
        if rc != 0 || list_ptr.is_null() {
            let _ = WlanCloseHandle(handle, std::ptr::null_mut());
            return (String::new(), String::new());
        }
        let count = (*list_ptr).num_items as usize;
        let items_base = (*list_ptr).items.as_ptr();
        let mut out = (String::new(), String::new());
        for i in 0..count {
            let iface = &*items_base.add(i);
            if iface.state != WLAN_INTERFACE_STATE_CONNECTED {
                continue;
            }
            let mut data_size: u32 = 0;
            let mut data_ptr: *mut c_void = std::ptr::null_mut();
            let qrc = WlanQueryInterface(
                handle,
                &iface.guid,
                WLAN_INTF_OPCODE_CURRENT_CONNECTION,
                std::ptr::null_mut(),
                &mut data_size,
                &mut data_ptr,
                std::ptr::null_mut(),
            );
            if qrc == 0 && !data_ptr.is_null() && data_size as usize >= std::mem::size_of::<WlanConnectionAttributes>() {
                let conn = &*(data_ptr as *const WlanConnectionAttributes);
                let slen = (conn.association.dot11_ssid.len as usize).min(32);
                let ssid = String::from_utf8_lossy(&conn.association.dot11_ssid.ssid[..slen])
                    .trim()
                    .to_string();
                let signal = format!("{}%", conn.association.wlan_signal_quality.min(100));
                WlanFreeMemory(data_ptr);
                if !ssid.is_empty() {
                    out = (ssid, signal);
                    break;
                }
            } else if !data_ptr.is_null() {
                WlanFreeMemory(data_ptr);
            }
        }
        WlanFreeMemory(list_ptr as *mut c_void);
        let _ = WlanCloseHandle(handle, std::ptr::null_mut());
        out
    }
}

#[cfg(not(windows))]
pub fn wifi_connection_info() -> (String, String) {
    (String::new(), String::new())
}

/// Resolves a Windows Known Folder (`desktop`, `public_desktop`, `downloads`, `documents`,
/// `pictures`, `videos`, `music`) using `SHGetKnownFolderPath`, handling OneDrive redirection.
#[cfg(windows)]
pub fn known_folder_path(kind: &str) -> Option<std::path::PathBuf> {
    use std::ffi::c_void;
    use std::path::PathBuf;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHGetKnownFolderPath(
            rfid: *const Guid,
            dw_flags: u32,
            h_token: isize,
            ppsz_path: *mut *mut u16,
        ) -> i32;
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoTaskMemFree(pv: *mut c_void);
    }

    let guid = match kind.trim().to_ascii_lowercase().as_str() {
        "desktop" => Guid { data1: 0xB4BF_CC3A, data2: 0xDB2C, data3: 0x424C, data4: [0xB0, 0x29, 0x7F, 0xE9, 0x9A, 0x87, 0xC6, 0x41] },
        "public_desktop" => Guid { data1: 0xC4AA_340D, data2: 0xF20F, data3: 0x4863, data4: [0xAF, 0xEF, 0xF8, 0x7E, 0xF2, 0xE6, 0xBA, 0x25] },
        "downloads" => Guid { data1: 0x374D_E290, data2: 0x123F, data3: 0x4565, data4: [0x91, 0x64, 0x39, 0xC4, 0x92, 0x5E, 0x46, 0x7B] },
        "documents" => Guid { data1: 0xFDD3_9AD0, data2: 0x238F, data3: 0x46AF, data4: [0xAD, 0xB4, 0x6C, 0x85, 0x48, 0x03, 0x69, 0xC7] },
        "pictures" => Guid { data1: 0x33E2_8130, data2: 0x4E1E, data3: 0x4676, data4: [0x83, 0x5A, 0x98, 0x39, 0x5C, 0x3B, 0xC3, 0xBB] },
        "videos" => Guid { data1: 0x1898_9B1D, data2: 0x99B5, data3: 0x455B, data4: [0x84, 0x1C, 0xAB, 0x7C, 0x74, 0xE4, 0xDD, 0xFC] },
        "music" => Guid { data1: 0x4BD8_D571, data2: 0x6D19, data3: 0x48D3, data4: [0xBE, 0x97, 0x42, 0x22, 0x20, 0x08, 0x0E, 0x43] },
        _ => return None,
    };

    unsafe {
        let mut ptr: *mut u16 = std::ptr::null_mut();
        let hr = SHGetKnownFolderPath(&guid, 0, 0, &mut ptr);
        if hr != 0 || ptr.is_null() {
            return None;
        }
        let mut len = 0usize;
        while *ptr.add(len) != 0 && len < 1024 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr, len);
        let s = String::from_utf16_lossy(slice);
        CoTaskMemFree(ptr as *mut c_void);
        if s.trim().is_empty() {
            None
        } else {
            Some(PathBuf::from(s))
        }
    }
}

#[cfg(not(windows))]
pub fn known_folder_path(_kind: &str) -> Option<std::path::PathBuf> {
    None
}


/// Returns the current Windows process Mandatory Integrity Level (`Untrusted`, `Low`,
/// `Medium`, `High`, `System`, or `unknown`) via in-process `advapi32` token query.
#[cfg(windows)]
pub fn process_integrity_level() -> &'static str {
    use std::ffi::c_void;
    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_INTEGRITY_LEVEL: u32 = 25;

    #[repr(C)]
    struct SidAndAttributes {
        sid: *mut c_void,
        attributes: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
        fn CloseHandle(handle: isize) -> i32;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(process: isize, desired_access: u32, token: *mut isize) -> i32;
        fn GetTokenInformation(
            token: isize,
            info_class: u32,
            info: *mut c_void,
            info_len: u32,
            return_len: *mut u32,
        ) -> i32;
        fn GetSidSubAuthorityCount(sid: *mut c_void) -> *mut u8;
        fn GetSidSubAuthority(sid: *mut c_void, sub_authority: u32) -> *mut u32;
    }

    unsafe {
        let mut token: isize = 0;
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 || token == 0 {
            return "unknown";
        }
        let mut needed: u32 = 0;
        let _ = GetTokenInformation(token, TOKEN_INTEGRITY_LEVEL, std::ptr::null_mut(), 0, &mut needed);
        if needed == 0 || needed > 4096 {
            let _ = CloseHandle(token);
            return "unknown";
        }
        let mut buf = vec![0u8; needed as usize];
        let ok = GetTokenInformation(
            token,
            TOKEN_INTEGRITY_LEVEL,
            buf.as_mut_ptr() as *mut c_void,
            needed,
            &mut needed,
        );
        let _ = CloseHandle(token);
        if ok == 0 {
            return "unknown";
        }
        let label = &*(buf.as_ptr() as *const SidAndAttributes);
        if label.sid.is_null() {
            return "unknown";
        }
        let count_ptr = GetSidSubAuthorityCount(label.sid);
        if count_ptr.is_null() || *count_ptr == 0 {
            return "unknown";
        }
        let rid_ptr = GetSidSubAuthority(label.sid, (*count_ptr as u32) - 1);
        if rid_ptr.is_null() {
            return "unknown";
        }
        match *rid_ptr {
            0x0000..=0x0FFF => "Untrusted",
            0x1000..=0x1FFF => "Low",
            0x2000..=0x2FFF => "Medium",
            0x3000..=0x3FFF => "High",
            _ => "System",
        }
    }
}

#[cfg(not(windows))]
pub fn process_integrity_level() -> &'static str {
    "non_windows"
}

/// Enumerates running `(image_name, pid)` pairs via in-process `CreateToolhelp32Snapshot`.
#[cfg(windows)]
fn enum_processes() -> Result<Vec<(String, u32)>, String> {
    const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
    const INVALID_HANDLE_VALUE: isize = -1;
    const MAX_PATH: usize = 260;

    #[repr(C)]
    struct ProcessEntry32W {
        dw_size: u32,
        cnt_usage: u32,
        th32_process_id: u32,
        th32_default_heap_id: usize,
        th32_module_id: u32,
        cnt_threads: u32,
        th32_parent_process_id: u32,
        pc_pri_class_base: i32,
        dw_flags: u32,
        sz_exe_file: [u16; MAX_PATH],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CloseHandle(handle: isize) -> i32;
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> isize;
        fn Process32FirstW(snapshot: isize, entry: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(snapshot: isize, entry: *mut ProcessEntry32W) -> i32;
        fn GetLastError() -> u32;
    }

    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == 0 || snap == INVALID_HANDLE_VALUE {
        let err = unsafe { GetLastError() };
        return Err(format!("CreateToolhelp32Snapshot failed (error {err})."));
    }
    let mut entry: ProcessEntry32W = unsafe { std::mem::zeroed() };
    entry.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
    let mut out = Vec::new();
    if unsafe { Process32FirstW(snap, &mut entry) } != 0 {
        loop {
            let name = decode_utf16_z(&entry.sz_exe_file);
            out.push((name, entry.th32_process_id));
            if unsafe { Process32NextW(snap, &mut entry) } == 0 {
                break;
            }
        }
    }
    unsafe { CloseHandle(snap) };
    Ok(out)
}

/// Checks whether a process matching a numeric PID or name substring is running (no `tasklist` spawn).
#[cfg(windows)]
pub fn process_running(target: &str) -> bool {
    let raw = target.trim();
    if raw.is_empty() {
        return false;
    }
    let Ok(procs) = enum_processes() else {
        return false;
    };
    let is_pid = raw.chars().all(|c| c.is_ascii_digit());
    let lowered = raw.to_lowercase();
    let needle = lowered.strip_suffix(".exe").unwrap_or(&lowered);
    procs.into_iter().any(|(name, pid)| {
        if is_pid {
            pid.to_string() == raw
        } else {
            let lo = name.to_lowercase();
            let stem = lo.strip_suffix(".exe").unwrap_or(&lo);
            stem.contains(needle)
        }
    })
}

#[cfg(not(windows))]
pub fn process_running(_target: &str) -> bool {
    false
}

/// Lists top RAM-consuming processes as `(name, pid, ram_mb)` via Win32 `K32GetProcessMemoryInfo`
/// without spawning `tasklist`.
#[cfg(windows)]
pub fn top_ram_processes(limit: usize) -> Result<Vec<(String, u32, f64)>, String> {
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    #[repr(C)]
    #[derive(Default)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
        fn CloseHandle(handle: isize) -> i32;
        fn K32GetProcessMemoryInfo(
            process: isize,
            pmc: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }

    let procs = enum_processes()?;
    let mut rows: Vec<(String, u32, f64)> = Vec::with_capacity(procs.len());
    for (raw_name, pid) in procs {
        if pid == 0 {
            continue;
        }
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if h == 0 {
            continue;
        }
        let mut pmc = ProcessMemoryCounters {
            cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
            ..Default::default()
        };
        let ok = unsafe { K32GetProcessMemoryInfo(h, &mut pmc, pmc.cb) };
        unsafe { CloseHandle(h) };
        if ok == 0 {
            continue;
        }
        let stem = raw_name
            .strip_suffix(".exe")
            .or_else(|| raw_name.strip_suffix(".EXE"))
            .unwrap_or(&raw_name)
            .to_string();
        let ram_mb = ((pmc.working_set_size as f64) / (1024.0 * 1024.0) * 10.0).round_ties_even() / 10.0;
        rows.push((stem, pid, ram_mb));
    }
    rows.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
    rows.truncate(limit);
    Ok(rows)
}

#[cfg(not(windows))]
pub fn top_ram_processes(_limit: usize) -> Result<Vec<(String, u32, f64)>, String> {
    Err("Native process memory query is only available on Windows.".to_string())
}

