use crate::model::DriveInfo;
use std::path::Path;

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    use std::process::Command;
    use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE, HWND};
    use windows::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDiskFreeSpaceW, GetDriveTypeW, GetLogicalDrives,
        GetVolumeInformationW,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
        SEE_MASK_INVOKEIDLIST, SHELLEXECUTEINFOW, SHFILEOPSTRUCTW, SHFileOperationW,
        ShellExecuteExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{SW_SHOW, SW_SHOWNORMAL};
    use windows::core::{PCWSTR, w};

    fn to_wide_null(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn to_wide_double_null(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain([0, 0]).collect()
    }

    pub fn list_drives() -> Vec<DriveInfo> {
        let mut drives = Vec::new();
        let mask = unsafe { GetLogicalDrives() };
        for i in 0..26u32 {
            if mask & (1 << i) == 0 {
                continue;
            }
            let letter = (b'A' + i as u8) as char;
            let root_str = format!("{letter}:\\");
            let wide = to_wide_null(OsStr::new(&root_str));

            let drive_type = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };
            // 0 = DRIVE_UNKNOWN, 1 = DRIVE_NO_ROOT_DIR
            if drive_type <= 1 {
                continue;
            }

            let mut free_available = 0u64;
            let mut total_bytes = 0u64;
            let mut total_free = 0u64;
            let ok_space = unsafe {
                GetDiskFreeSpaceExW(
                    PCWSTR(wide.as_ptr()),
                    Some(&mut free_available),
                    Some(&mut total_bytes),
                    Some(&mut total_free),
                )
            }
            .is_ok();

            if !ok_space {
                // Skip unmounted optical/removable drives with no media.
                continue;
            }

            let mut vol_name = [0u16; 261];
            let mut fs_name = [0u16; 65];
            let _ = unsafe {
                GetVolumeInformationW(
                    PCWSTR(wide.as_ptr()),
                    Some(&mut vol_name),
                    None,
                    None,
                    None,
                    Some(&mut fs_name),
                )
            };

            let label = utf16_cstr_to_string(&vol_name);
            let fs = utf16_cstr_to_string(&fs_name);

            let mut spc = 0u32;
            let mut bps = 0u32;
            let mut free_clusters = 0u32;
            let mut total_clusters = 0u32;
            let cluster_size = if unsafe {
                GetDiskFreeSpaceW(
                    PCWSTR(wide.as_ptr()),
                    Some(&mut spc),
                    Some(&mut bps),
                    Some(&mut free_clusters),
                    Some(&mut total_clusters),
                )
            }
            .is_ok()
                && spc > 0
                && bps > 0
            {
                (spc as u64).saturating_mul(bps as u64)
            } else {
                4096
            };

            drives.push(DriveInfo {
                letter,
                path: PathBuf::from(root_str),
                label,
                fs_name: fs,
                total_bytes,
                free_bytes: total_free,
                cluster_size,
            });
        }
        drives
    }

    pub fn is_elevated() -> bool {
        unsafe {
            let mut token = HANDLE::default();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
                return false;
            }
            let mut elevation = TOKEN_ELEVATION::default();
            let mut ret_len = 0u32;
            let ok = GetTokenInformation(
                token,
                TokenElevation,
                Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut ret_len,
            )
            .is_ok();
            let _ = CloseHandle(token);
            ok && elevation.TokenIsElevated != 0
        }
    }

    pub fn relaunch_as_admin(target_path: Option<&Path>) -> Result<bool, String> {
        let exe = std::env::current_exe()
            .map_err(|e| format!("Failed to locate current executable: {e}"))?;
        let exe_wide = to_wide_null(exe.as_os_str());
        let args_wide: Option<Vec<u16>> = target_path.map(|p| {
            let quoted = quote_windows_arg(&p.to_string_lossy());
            to_wide_null(OsStr::new(&quoted))
        });

        let params_ptr = args_wide
            .as_ref()
            .map(|v| PCWSTR(v.as_ptr()))
            .unwrap_or(PCWSTR::null());

        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            hwnd: HWND::default(),
            lpVerb: w!("runas"),
            lpFile: PCWSTR(exe_wide.as_ptr()),
            lpParameters: params_ptr,
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };

        match unsafe { ShellExecuteExW(&mut sei) } {
            Ok(()) => Ok(true),
            Err(err) => {
                if err.code() == ERROR_CANCELLED.to_hresult() {
                    Ok(false)
                } else {
                    Err(format!("Failed to relaunch as Administrator: {err}"))
                }
            }
        }
    }

    pub fn open_in_explorer(path: &Path) -> Result<(), String> {
        if path.is_dir() {
            Command::new("explorer.exe")
                .arg(path)
                .spawn()
                .map_err(|e| format!("Failed to open Explorer: {e}"))?;
        } else {
            let raw = format!("/select,\"{}\"", path.to_string_lossy());
            Command::new("explorer.exe")
                .raw_arg(raw)
                .spawn()
                .map_err(|e| format!("Failed to select file in Explorer: {e}"))?;
        }
        Ok(())
    }

    pub fn show_properties(path: &Path) -> Result<(), String> {
        let wide = to_wide_null(path.as_os_str());
        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_INVOKEIDLIST,
            hwnd: HWND::default(),
            lpVerb: w!("properties"),
            lpFile: PCWSTR(wide.as_ptr()),
            nShow: SW_SHOW.0,
            ..Default::default()
        };
        unsafe { ShellExecuteExW(&mut sei) }
            .map_err(|e| format!("Failed to open Properties dialog: {e}"))
    }

    pub fn move_to_recycle_bin(path: &Path) -> Result<(), String> {
        let wide = to_wide_double_null(path.as_os_str());
        let mut op = SHFILEOPSTRUCTW {
            hwnd: HWND::default(),
            wFunc: FO_DELETE,
            pFrom: PCWSTR(wide.as_ptr()),
            pTo: PCWSTR::null(),
            fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16,
            ..Default::default()
        };
        let code = unsafe { SHFileOperationW(&mut op) };
        if code == 0 && !op.fAnyOperationsAborted.as_bool() {
            Ok(())
        } else {
            Err(format!("Failed to move item to Recycle Bin (code {code})"))
        }
    }

    pub(crate) fn query_volume_info(path: &Path) -> (String, u64, u64, u64) {
        let root = volume_root_for_path(path);
        let wide = to_wide_null(OsStr::new(&root));

        let mut fs_buf = [0u16; 65];
        let _ = unsafe {
            GetVolumeInformationW(
                PCWSTR(wide.as_ptr()),
                None,
                None,
                None,
                None,
                Some(&mut fs_buf),
            )
        };
        let fs_name = utf16_cstr_to_string(&fs_buf);

        let mut spc = 0u32;
        let mut bps = 0u32;
        let mut fc = 0u32;
        let mut tc = 0u32;
        let cluster_size = if unsafe {
            GetDiskFreeSpaceW(
                PCWSTR(wide.as_ptr()),
                Some(&mut spc),
                Some(&mut bps),
                Some(&mut fc),
                Some(&mut tc),
            )
        }
        .is_ok()
            && spc > 0
            && bps > 0
        {
            (spc as u64).saturating_mul(bps as u64)
        } else {
            4096
        };

        let mut free_avail = 0u64;
        let mut total = 0u64;
        let mut free = 0u64;
        let _ = unsafe {
            GetDiskFreeSpaceExW(
                PCWSTR(wide.as_ptr()),
                Some(&mut free_avail),
                Some(&mut total),
                Some(&mut free),
            )
        };

        (fs_name, cluster_size, total, free)
    }

    pub(crate) fn volume_root_for_path(path: &Path) -> String {
        let s = path.to_string_lossy();
        let trimmed = s.strip_prefix(r"\\?\").unwrap_or(&s);
        let bytes = trimmed.as_bytes();
        if bytes.len() >= 2 && bytes[1] == b':' {
            let letter = (bytes[0] as char).to_ascii_uppercase();
            return format!("{letter}:\\");
        }
        if let Some(rest) = trimmed.strip_prefix(r"\\") {
            let mut parts = rest.split('\\').filter(|p| !p.is_empty());
            if let (Some(server), Some(share)) = (parts.next(), parts.next()) {
                return format!("\\\\{server}\\{share}\\");
            }
        }
        trimmed.to_string()
    }

    fn utf16_cstr_to_string(buf: &[u16]) -> String {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn list_drives() -> Vec<DriveInfo> {
        Vec::new()
    }
    pub fn is_elevated() -> bool {
        false
    }
    pub fn relaunch_as_admin(_target_path: Option<&Path>) -> Result<bool, String> {
        Err("Admin elevation is only supported on Windows".to_string())
    }
    pub fn open_in_explorer(_path: &Path) -> Result<(), String> {
        Err("Explorer integration is only supported on Windows".to_string())
    }
    pub fn show_properties(_path: &Path) -> Result<(), String> {
        Err("Properties dialog is only supported on Windows".to_string())
    }
    pub fn move_to_recycle_bin(_path: &Path) -> Result<(), String> {
        Err("Recycle Bin is only supported on Windows".to_string())
    }
    pub(crate) fn query_volume_info(_path: &Path) -> (String, u64, u64, u64) {
        ("Unknown".to_string(), 4096, 0, 0)
    }
}

/// Quotes a single Windows command-line argument according to `CommandLineToArgvW` rules
/// so spaces and trailing backslashes (such as `C:\` or `C:\Program Files\Git\`) round-trip intact.
pub(crate) fn quote_windows_arg(arg: &str) -> String {
    let mut out = String::with_capacity(arg.len() + 4);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            for _ in 0..(backslashes * 2 + 1) {
                out.push('\\');
            }
            out.push('"');
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                out.push('\\');
            }
            backslashes = 0;
            out.push(ch);
        }
    }
    // Double any trailing backslashes so the closing quote is not escaped.
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

pub use crate::scanner::context_menu::{
    is_explorer_context_menu_registered, register_explorer_context_menu,
    sync_explorer_context_menu, unregister_explorer_context_menu,
};
pub(crate) use imp::query_volume_info;
pub use imp::{
    is_elevated, list_drives, move_to_recycle_bin, open_in_explorer, relaunch_as_admin,
    show_properties,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_windows_arg_handles_spaces_and_trailing_backslashes() {
        assert_eq!(
            quote_windows_arg(r"C:\Program Files\Git"),
            r#""C:\Program Files\Git""#
        );
        assert_eq!(quote_windows_arg(r"C:\"), r#""C:\\""#);
        assert_eq!(
            quote_windows_arg(r"C:\Program Files\Git\"),
            r#""C:\Program Files\Git\\""#
        );
        assert_eq!(
            quote_windows_arg(r"\\server\share\dir"),
            r#""\\server\share\dir""#
        );
    }
}
