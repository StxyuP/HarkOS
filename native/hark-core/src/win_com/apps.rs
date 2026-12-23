//! Native Windows installed-app discovery (`shell:AppsFolder` and Registry `App Paths`).

/// Discovered Windows application entry backed by an OS-native source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeApp {
    pub name: String,
    pub launch_kind: &'static str,
    pub target: String,
    pub source: &'static str,
    pub exe_stem: String,
}

#[cfg(windows)]
mod imp {
    use super::NativeApp;
    use std::path::Path;
    use windows::core::{HSTRING, PCWSTR, PWSTR};
    use windows::Win32::System::Com::{
        CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED,
    };
    use windows::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
        HKEY_LOCAL_MACHINE, KEY_READ, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
    };
    use windows::Win32::UI::Shell::{
        BHID_EnumItems, IEnumShellItems, IShellItem, SHCreateItemFromParsingName,
        SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
    };

    /// Converts a COM-allocated `PWSTR` to `String` and frees it via `CoTaskMemFree`.
    unsafe fn take_pwstr(ptr: PWSTR) -> String {
        if ptr.is_null() {
            return String::new();
        }
        let s = ptr.to_string().unwrap_or_default();
        CoTaskMemFree(Some(ptr.0 as *const _));
        s
    }

    /// Reads an expandable or plain string value from an open Registry key.
    fn reg_read_default_str(hkey: HKEY) -> Option<String> {
        let mut val_type = REG_VALUE_TYPE(0);
        let mut byte_len: u32 = 0;
        let status = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR::null(),
                None,
                Some(&mut val_type),
                None,
                Some(&mut byte_len),
            )
        };
        if status.is_err() || byte_len == 0 || !matches!(val_type, REG_SZ | REG_EXPAND_SZ) {
            return None;
        }
        let u16_len = (byte_len as usize).div_ceil(2) + 1;
        let mut buf: Vec<u16> = vec![0u16; u16_len];
        let mut out_bytes = (buf.len() * 2) as u32;
        let status = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR::null(),
                None,
                Some(&mut val_type),
                Some(buf.as_mut_ptr() as *mut u8),
                Some(&mut out_bytes),
            )
        };
        if status.is_err() {
            return None;
        }
        let raw = crate::win32_native::decode_utf16_z(&buf);
        let trimmed = raw.trim().trim_matches('"').trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    }

    /// Enumerates installed Win32, Electron, PWA, and Microsoft Store/UWP apps via `shell:AppsFolder`.
    pub fn enumerate_apps_folder() -> Vec<NativeApp> {
        thread_local! {
            static INIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        }
        INIT.with(|done| {
            if !done.get() {
                let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                done.set(true);
            }
        });

        let folder_name = HSTRING::from("shell:AppsFolder");
        let Ok(folder): windows::core::Result<IShellItem> =
            (unsafe { SHCreateItemFromParsingName(&folder_name, None) })
        else {
            return Vec::new();
        };
        let Ok(enum_items): windows::core::Result<IEnumShellItems> =
            (unsafe { folder.BindToHandler(None, &BHID_EnumItems) })
        else {
            return Vec::new();
        };

        let mut out: Vec<NativeApp> = Vec::new();
        loop {
            let mut slots: [Option<IShellItem>; 16] = Default::default();
            let mut fetched: u32 = 0;
            let hr = unsafe { enum_items.Next(&mut slots, Some(&mut fetched)) };
            if hr.is_err() || fetched == 0 {
                break;
            }
            for item in slots.into_iter().take(fetched as usize).flatten() {
                let display = unsafe { item.GetDisplayName(SIGDN_NORMALDISPLAY) }
                    .map(|p| unsafe { take_pwstr(p) })
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                let parse_id = unsafe { item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING) }
                    .map(|p| unsafe { take_pwstr(p) })
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                if display.is_empty() || parse_id.is_empty() {
                    continue;
                }
                let exe_stem = Path::new(&parse_id)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                out.push(NativeApp {
                    name: display,
                    launch_kind: "aumid",
                    target: format!("shell:AppsFolder\\{parse_id}"),
                    source: "apps_folder",
                    exe_stem,
                });
            }
        }
        out
    }

    /// Enumerates executable registrations from `HKLM`/`HKCU` `SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths`.
    pub fn enumerate_registry_app_paths() -> Vec<NativeApp> {
        let subkey = HSTRING::from(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths");
        let mut out: Vec<NativeApp> = Vec::new();
        for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            let mut root = HKEY::default();
            if unsafe { RegOpenKeyExW(hive, &subkey, None, KEY_READ, &mut root) }.is_err() {
                continue;
            }
            let mut idx: u32 = 0;
            loop {
                let mut name_buf = [0u16; 260];
                let mut name_len = name_buf.len() as u32;
                let st = unsafe {
                    RegEnumKeyExW(
                        root,
                        idx,
                        Some(PWSTR(name_buf.as_mut_ptr())),
                        &mut name_len,
                        None,
                        None,
                        None,
                        None,
                    )
                };
                if st.is_err() {
                    break;
                }
                idx += 1;
                let key_name = crate::win32_native::decode_utf16_z(&name_buf[..name_len as usize]);
                if key_name.trim().is_empty() {
                    continue;
                }
                let key_w = HSTRING::from(key_name.as_str());
                let mut child = HKEY::default();
                if unsafe { RegOpenKeyExW(root, &key_w, None, KEY_READ, &mut child) }.is_err() {
                    continue;
                }
                let val_opt = reg_read_default_str(child);
                let _ = unsafe { RegCloseKey(child) };
                let Some(exe_path) = val_opt else {
                    continue;
                };
                if !Path::new(&exe_path).is_file() {
                    continue;
                }
                let stem = key_name
                    .strip_suffix(".exe")
                    .or_else(|| key_name.strip_suffix(".EXE"))
                    .unwrap_or(&key_name)
                    .trim()
                    .to_string();
                if stem.is_empty() {
                    continue;
                }
                out.push(NativeApp {
                    name: stem.clone(),
                    launch_kind: "exe",
                    target: exe_path,
                    source: "app_paths",
                    exe_stem: stem,
                });
            }
            let _ = unsafe { RegCloseKey(root) };
        }
        out
    }
}

#[cfg(not(windows))]
mod imp {
    use super::NativeApp;

    pub fn enumerate_apps_folder() -> Vec<NativeApp> {
        Vec::new()
    }

    pub fn enumerate_registry_app_paths() -> Vec<NativeApp> {
        Vec::new()
    }
}

/// Lists all Windows apps visible in `shell:AppsFolder` (empty on non-Windows).
pub fn enumerate_apps_folder() -> Vec<NativeApp> {
    imp::enumerate_apps_folder()
}

/// Lists registered executables from Windows Registry `App Paths` (empty on non-Windows).
pub fn enumerate_registry_app_paths() -> Vec<NativeApp> {
    imp::enumerate_registry_app_paths()
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn native_windows_app_sources_enumerate_fast_and_cover_core_apps() {
        let t0 = std::time::Instant::now();
        let folder = enumerate_apps_folder();
        let folder_ms = t0.elapsed().as_millis();
        let t1 = std::time::Instant::now();
        let reg = enumerate_registry_app_paths();
        let reg_ms = t1.elapsed().as_millis();
        assert!(!folder.is_empty(), "shell:AppsFolder should return installed Windows apps");
        assert!(folder_ms < 2000, "shell:AppsFolder took {folder_ms}ms");
        assert!(reg_ms < 1000, "App Paths took {reg_ms}ms");
        let _ = reg;
    }
}
