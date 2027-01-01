use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

static NATIVE_MENU_DARK_MODE: AtomicBool = AtomicBool::new(true);

/// Custom BoughByte actions inserted at the top of the native Windows Explorer context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoughByteMenuAction {
    RescanFolder,
    FocusInTreemap,
    AskAi,
    CopyFullPath,
    Delete,
}

/// Outcome of displaying the native Windows Explorer shell context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeMenuResult {
    /// The user selected one of BoughByte's custom actions at the top of the menu.
    Custom(BoughByteMenuAction),
    /// The user invoked a native Windows Shell / Explorer verb (Open, Delete, Properties, 7-Zip, etc.).
    ShellCommandInvoked {
        /// Whether the target path still exists on disk right after invoking the shell command.
        path_exists_after: bool,
    },
    /// The menu was dismissed without choosing an item, or the invoked command was cancelled.
    Cancelled,
}

/// Outcome of displaying the native Windows Explorer shell context menu for multiple items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MultiMenuResult {
    /// User chose "Copy N Paths".
    CopyAllPaths,
    /// User chose "Move N items to Recycle Bin" from the cross-folder menu.
    DeleteAllToRecycleBin,
    /// User invoked a native Windows Shell verb on all selected items (Delete, Copy, Cut, 7-Zip, Properties, etc.).
    ShellCommandInvoked {
        /// Paths from the selection that no longer exist on disk after the shell command completed.
        removed_paths: Vec<PathBuf>,
    },
    /// The menu was dismissed without choosing an item, or the invoked command was cancelled.
    Cancelled,
}

/// Label displayed in Windows Explorer's right-click context menu.
pub(crate) const EXPLORER_MENU_LABEL: &str = "Scan with BoughByte";

/// Specification of a single HKCU Windows Explorer shell verb registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ExplorerMenuEntrySpec {
    pub key_path: &'static str,
    pub command_arg: &'static str,
}

/// All HKCU registry keys used to register "Scan with BoughByte" in Windows Explorer
/// for folders, folder backgrounds, drives, and files (without requiring Administrator rights).
pub(crate) const EXPLORER_MENU_SPECS: [ExplorerMenuEntrySpec; 4] = [
    ExplorerMenuEntrySpec {
        key_path: r"Software\Classes\Directory\shell\BoughByte",
        command_arg: "%1",
    },
    ExplorerMenuEntrySpec {
        key_path: r"Software\Classes\Directory\Background\shell\BoughByte",
        command_arg: "%V",
    },
    ExplorerMenuEntrySpec {
        key_path: r"Software\Classes\Drive\shell\BoughByte",
        command_arg: "%1",
    },
    ExplorerMenuEntrySpec {
        key_path: r"Software\Classes\*\shell\BoughByte",
        command_arg: "%1",
    },
];

/// Strips extended-length prefixes (`\\?\` / `\\?\UNC\`) and normalizes separators for Windows Shell APIs.
pub(crate) fn normalize_shell_path(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    let stripped = if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        raw.into_owned()
    };

    let normalized = stripped.replace('/', "\\");
    let bytes = normalized.as_bytes();
    if bytes.len() == 2 && bytes[1] == b':' {
        PathBuf::from(format!("{normalized}\\"))
    } else {
        PathBuf::from(normalized)
    }
}

/// Formats the standard Win32 `Icon` REG_SZ value (`<exe_path>,0`).
pub(crate) fn format_explorer_icon_value(exe_path: &Path) -> String {
    let clean = normalize_shell_path(exe_path);
    format!("{},0", clean.to_string_lossy())
}

/// Formats the Win32 `command\(Default)` REG_SZ value (`"<exe_path>" "<placeholder>"`).
pub(crate) fn format_explorer_command_value(exe_path: &Path, arg_placeholder: &str) -> String {
    let clean = normalize_shell_path(exe_path);
    format!("\"{}\" \"{}\"", clean.to_string_lossy(), arg_placeholder)
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::{OsStr, c_void};
    use std::os::windows::ffi::OsStrExt;
    use std::sync::{Mutex, OnceLock};
    use std::time::Duration;
    use windows::Win32::Foundation::{
        BOOL, ERROR_CANCELLED, ERROR_CLASS_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND,
        ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WIN32_ERROR,
        WPARAM,
    };
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
    use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
        REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegOpenKeyExW,
        RegQueryValueExW, RegSetValueExW,
    };
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{
        CMF_EXPLORE, CMF_NORMAL, CMIC_MASK_PTINVOKE, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX,
        GCS_VERBW, IContextMenu, IContextMenu2, IContextMenu3, IShellFolder, SEE_MASK_UNICODE,
        SHBindToParent, SHParseDisplayName,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        GWLP_USERDATA, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW,
        GetWindowThreadProcessId, HMENU, InsertMenuItemW, MENUITEMINFOW, MFT_SEPARATOR, MIIM_FTYPE,
        MIIM_ID, MIIM_STRING, PostMessageW, RegisterClassW, SW_SHOWNORMAL, SetForegroundWindow,
        SetWindowLongPtrW, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx,
        WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR, WM_NULL, WNDCLASSW,
        WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows::core::{HRESULT, Interface, PCSTR, PCWSTR, PWSTR, s, w};

    const UXTHEME_ORDINAL_ALLOW_DARK_MODE_FOR_WINDOW: usize = 133;
    const UXTHEME_ORDINAL_SET_PREFERRED_APP_MODE: usize = 135;
    const UXTHEME_ORDINAL_FLUSH_MENU_THEMES: usize = 136;

    const PREFERRED_APP_MODE_FORCE_DARK: i32 = 2;
    const PREFERRED_APP_MODE_FORCE_LIGHT: i32 = 3;

    const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
    const DWMWA_USE_IMMERSIVE_DARK_MODE_BEFORE_20H1: u32 = 19;

    type RawFarProc = unsafe extern "system" fn() -> isize;
    type SetPreferredAppModeFn = unsafe extern "system" fn(i32) -> i32;
    type FlushMenuThemesFn = unsafe extern "system" fn();
    type AllowDarkModeForWindowFn = unsafe extern "system" fn(HWND, BOOL) -> BOOL;
    type SetWindowThemeFn = unsafe extern "system" fn(HWND, PCWSTR, PCWSTR) -> HRESULT;
    type DwmSetWindowAttributeFn =
        unsafe extern "system" fn(HWND, u32, *const c_void, u32) -> HRESULT;

    struct NativeThemeApis {
        set_preferred_app_mode: Option<SetPreferredAppModeFn>,
        flush_menu_themes: Option<FlushMenuThemesFn>,
        allow_dark_mode_for_window: Option<AllowDarkModeForWindowFn>,
        set_window_theme: Option<SetWindowThemeFn>,
        dwm_set_window_attribute: Option<DwmSetWindowAttributeFn>,
    }

    static NATIVE_THEME_APIS: OnceLock<NativeThemeApis> = OnceLock::new();
    static NATIVE_THEME_LOCK: Mutex<()> = Mutex::new(());

    fn native_theme_apis() -> &'static NativeThemeApis {
        NATIVE_THEME_APIS.get_or_init(|| {
            // Keep uxtheme.dll and dwmapi.dll loaded for the lifetime of the process
            // so resolved function pointers stay valid without repeated LoadLibrary calls.
            let (
                set_preferred_app_mode,
                flush_menu_themes,
                allow_dark_mode_for_window,
                set_window_theme,
            ) = match unsafe { LoadLibraryW(w!("uxtheme.dll")) } {
                Ok(uxtheme) => unsafe {
                    let set_mode = GetProcAddress(
                        uxtheme,
                        PCSTR(UXTHEME_ORDINAL_SET_PREFERRED_APP_MODE as *const u8),
                    )
                    .map(|f| std::mem::transmute::<RawFarProc, SetPreferredAppModeFn>(f));

                    let flush = GetProcAddress(
                        uxtheme,
                        PCSTR(UXTHEME_ORDINAL_FLUSH_MENU_THEMES as *const u8),
                    )
                    .map(|f| std::mem::transmute::<RawFarProc, FlushMenuThemesFn>(f));

                    let allow_win = GetProcAddress(
                        uxtheme,
                        PCSTR(UXTHEME_ORDINAL_ALLOW_DARK_MODE_FOR_WINDOW as *const u8),
                    )
                    .map(|f| std::mem::transmute::<RawFarProc, AllowDarkModeForWindowFn>(f));

                    let set_win_theme = GetProcAddress(uxtheme, s!("SetWindowTheme"))
                        .map(|f| std::mem::transmute::<RawFarProc, SetWindowThemeFn>(f));

                    (set_mode, flush, allow_win, set_win_theme)
                },
                Err(_) => (None, None, None, None),
            };

            let dwm_set_window_attribute = match unsafe { LoadLibraryW(w!("dwmapi.dll")) } {
                Ok(dwmapi) => unsafe {
                    GetProcAddress(dwmapi, s!("DwmSetWindowAttribute"))
                        .map(|f| std::mem::transmute::<RawFarProc, DwmSetWindowAttributeFn>(f))
                },
                Err(_) => None,
            };

            NativeThemeApis {
                set_preferred_app_mode,
                flush_menu_themes,
                allow_dark_mode_for_window,
                set_window_theme,
                dwm_set_window_attribute,
            }
        })
    }

    pub(super) fn apply_app_menu_theme(dark: bool) {
        let apis = native_theme_apis();
        let _guard = NATIVE_THEME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mode = if dark {
            PREFERRED_APP_MODE_FORCE_DARK
        } else {
            PREFERRED_APP_MODE_FORCE_LIGHT
        };
        if let Some(set_preferred_app_mode) = apis.set_preferred_app_mode {
            unsafe {
                let _ = set_preferred_app_mode(mode);
            }
        }
        if let Some(flush_menu_themes) = apis.flush_menu_themes {
            unsafe {
                flush_menu_themes();
            }
        }
    }

    fn apply_window_menu_theme(hwnd: HWND, dark: bool) {
        if hwnd.is_invalid() {
            return;
        }
        let apis = native_theme_apis();
        let dark_bool = BOOL::from(dark);

        if let Some(allow_dark_mode_for_window) = apis.allow_dark_mode_for_window {
            unsafe {
                let _ = allow_dark_mode_for_window(hwnd, dark_bool);
            }
        }

        if let Some(set_window_theme) = apis.set_window_theme {
            let theme_name = if dark {
                w!("DarkMode_Explorer")
            } else {
                w!("Explorer")
            };
            unsafe {
                let _ = set_window_theme(hwnd, theme_name, PCWSTR::null());
            }
        }

        if let Some(dwm_set_window_attribute) = apis.dwm_set_window_attribute {
            let attr_ptr = (&dark_bool as *const BOOL).cast::<c_void>();
            let attr_size = std::mem::size_of::<BOOL>() as u32;
            unsafe {
                let hr = dwm_set_window_attribute(
                    hwnd,
                    DWMWA_USE_IMMERSIVE_DARK_MODE,
                    attr_ptr,
                    attr_size,
                );
                if hr.is_err() {
                    let _ = dwm_set_window_attribute(
                        hwnd,
                        DWMWA_USE_IMMERSIVE_DARK_MODE_BEFORE_20H1,
                        attr_ptr,
                        attr_size,
                    );
                }
            }
        }

        if let Some(flush_menu_themes) = apis.flush_menu_themes {
            let _guard = NATIVE_THEME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            unsafe {
                flush_menu_themes();
            }
        }
    }

    const CMD_ID_FIRST: u32 = 1;
    const CMD_ID_LAST: u32 = 0x6FFF;

    const CMD_RESCAN_FOLDER: u32 = 0x7001;
    const CMD_FOCUS_TREEMAP: u32 = 0x7002;
    const CMD_COPY_FULL_PATH: u32 = 0x7003;
    const CMD_MULTI_DELETE: u32 = 0x7004;
    const CMD_MULTI_OPEN_PARENT: u32 = 0x7005;
    const CMD_ASK_AI: u32 = 0x7006;

    const HELPER_CLASS_NAME: PCWSTR = w!("BoughByteNativeContextMenuHost");

    static CLASS_REGISTERED: OnceLock<Result<(), String>> = OnceLock::new();

    fn to_wide_null(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn str_to_wide_null(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    struct OleGuard;

    impl OleGuard {
        fn init() -> Result<Self, String> {
            unsafe { OleInitialize(None) }
                .map_err(|e| format!("Failed to initialize OLE STA for context menu: {e}"))?;
            Ok(Self)
        }
    }

    impl Drop for OleGuard {
        fn drop(&mut self) {
            unsafe { OleUninitialize() };
        }
    }

    struct PidlGuard(*mut ITEMIDLIST);

    impl Drop for PidlGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CoTaskMemFree(Some(self.0.cast())) };
            }
        }
    }

    struct MenuGuard(HMENU);

    impl Drop for MenuGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                let _ = unsafe { DestroyMenu(self.0) };
            }
        }
    }

    struct WindowGuard(HWND);

    impl Drop for WindowGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    SetWindowLongPtrW(self.0, GWLP_USERDATA, 0);
                    let _ = DestroyWindow(self.0);
                }
            }
        }
    }

    struct WindowUserDataGuard(HWND);

    impl Drop for WindowUserDataGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe { SetWindowLongPtrW(self.0, GWLP_USERDATA, 0) };
            }
        }
    }

    struct RegKeyGuard(HKEY);

    impl Drop for RegKeyGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                let _ = unsafe { RegCloseKey(self.0) };
            }
        }
    }

    struct MenuHandlerState {
        cm2: Option<IContextMenu2>,
        cm3: Option<IContextMenu3>,
    }

    unsafe extern "system" fn context_menu_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR => {
                let ptr =
                    unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const MenuHandlerState;
                if let Some(state) = unsafe { ptr.as_ref() } {
                    if let Some(ref cm3) = state.cm3 {
                        let mut lresult = LRESULT(0);
                        if unsafe { cm3.HandleMenuMsg2(msg, wparam, lparam, Some(&mut lresult)) }
                            .is_ok()
                        {
                            return lresult;
                        }
                    } else if msg != WM_MENUCHAR
                        && let Some(ref cm2) = state.cm2
                        && unsafe { cm2.HandleMenuMsg(msg, wparam, lparam) }.is_ok()
                    {
                        return LRESULT(0);
                    }
                }
            }
            _ => {}
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    fn ensure_helper_window_class(hinstance: HINSTANCE) -> Result<(), String> {
        CLASS_REGISTERED
            .get_or_init(|| {
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(context_menu_wnd_proc),
                    hInstance: hinstance,
                    lpszClassName: HELPER_CLASS_NAME,
                    ..Default::default()
                };
                let atom = unsafe { RegisterClassW(&wc) };
                if atom == 0 {
                    let err = windows::core::Error::from_win32();
                    if err.code() != ERROR_CLASS_ALREADY_EXISTS.to_hresult() {
                        return Err(format!(
                            "Failed to register context menu helper window class: {err}"
                        ));
                    }
                }
                Ok(())
            })
            .clone()
    }

    fn insert_menu_string(hmenu: HMENU, position: u32, id: u32, label: &str) -> Result<(), String> {
        let mut wide = str_to_wide_null(label);
        let mii = MENUITEMINFOW {
            cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_ID | MIIM_STRING,
            wID: id,
            dwTypeData: PWSTR(wide.as_mut_ptr()),
            ..Default::default()
        };
        unsafe { InsertMenuItemW(hmenu, position, true, &mii) }
            .map_err(|e| format!("Failed to insert custom context menu item '{label}': {e}"))
    }

    fn insert_menu_separator(hmenu: HMENU, position: u32) -> Result<(), String> {
        let mii = MENUITEMINFOW {
            cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_FTYPE,
            fType: MFT_SEPARATOR,
            ..Default::default()
        };
        unsafe { InsertMenuItemW(hmenu, position, true, &mii) }
            .map_err(|e| format!("Failed to insert context menu separator: {e}"))
    }

    fn normalize_absolute_shell_path(path: &Path) -> PathBuf {
        if path.is_absolute() {
            normalize_shell_path(path)
        } else {
            let joined = std::env::current_dir()
                .map(|cwd| cwd.join(path))
                .unwrap_or_else(|_| path.to_path_buf());
            normalize_shell_path(&joined)
        }
    }

    fn shared_parent_folder(paths: &[PathBuf]) -> Option<PathBuf> {
        let first_parent = paths
            .first()
            .and_then(|p| p.parent())
            .filter(|p| !p.as_os_str().is_empty())?;
        let first_str = first_parent.to_string_lossy();
        for path in &paths[1..] {
            let parent = path.parent().filter(|p| !p.as_os_str().is_empty())?;
            if !parent.to_string_lossy().eq_ignore_ascii_case(&first_str) {
                return None;
            }
        }
        Some(first_parent.to_path_buf())
    }

    pub fn show_native_context_menu(path: &Path, is_dir: bool) -> Result<NativeMenuResult, String> {
        let target_path = normalize_absolute_shell_path(path);

        // Always execute COM/Shell popup tracking on a dedicated STA thread so it never
        // conflicts with eframe's UI thread or an already-initialized COM apartment.
        let handle = std::thread::Builder::new()
            .name("boughbyte-ctx-menu".to_string())
            .spawn(move || show_native_context_menu_sta(&target_path, is_dir))
            .map_err(|e| format!("Failed to spawn context menu STA thread: {e}"))?;

        handle
            .join()
            .map_err(|_| "Context menu thread panicked unexpectedly".to_string())?
    }

    pub fn show_native_context_menu_multi(paths: &[PathBuf]) -> Result<MultiMenuResult, String> {
        if paths.is_empty() {
            return Ok(MultiMenuResult::Cancelled);
        }
        let target_paths: Vec<PathBuf> = paths
            .iter()
            .map(|p| normalize_absolute_shell_path(p))
            .collect();

        let handle = std::thread::Builder::new()
            .name("boughbyte-ctx-menu-multi".to_string())
            .spawn(move || show_native_context_menu_multi_sta(&target_paths))
            .map_err(|e| format!("Failed to spawn multi context menu STA thread: {e}"))?;

        handle
            .join()
            .map_err(|_| "Multi context menu thread panicked unexpectedly".to_string())?
    }

    struct PopulatedMenu {
        context_menu: IContextMenu,
        cm2: Option<IContextMenu2>,
        cm3: Option<IContextMenu3>,
        hmenu: MenuGuard,
        _pidl_guard: PidlGuard,
    }

    struct PopulatedMultiMenu {
        context_menu: IContextMenu,
        cm2: Option<IContextMenu2>,
        cm3: Option<IContextMenu3>,
        hmenu: MenuGuard,
        _pidl_guards: Vec<PidlGuard>,
    }

    fn is_shell_delete_verb(context_menu: &IContextMenu, offset: usize) -> bool {
        let mut buf = [0u16; 64];
        let res = unsafe {
            context_menu.GetCommandString(
                offset,
                GCS_VERBW,
                None,
                windows::core::PSTR(buf.as_mut_ptr().cast::<u8>()),
                buf.len() as u32,
            )
        };
        if res.is_err() {
            return false;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let verb = String::from_utf16_lossy(&buf[..end]);
        verb.eq_ignore_ascii_case("delete")
    }

    fn current_process_foreground_hwnd() -> HWND {
        let fg = unsafe { GetForegroundWindow() };
        if fg.is_invalid() {
            return HWND::default();
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(fg, Some(&mut pid)) };
        if pid == std::process::id() {
            fg
        } else {
            HWND::default()
        }
    }

    fn populate_native_menu(
        helper_hwnd: HWND,
        path: &Path,
        is_dir: bool,
    ) -> Result<PopulatedMenu, String> {
        let wide_path = to_wide_null(path.as_os_str());
        let mut full_pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        unsafe { SHParseDisplayName(PCWSTR(wide_path.as_ptr()), None, &mut full_pidl, 0, None) }
            .map_err(|e| {
                format!(
                    "Failed to resolve Windows shell item for '{}': {e}",
                    path.display()
                )
            })?;
        let pidl_guard = PidlGuard(full_pidl);

        // `child_pidl` points inside `full_pidl` and must NOT be freed independently.
        let mut child_pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        let parent_folder: IShellFolder =
            unsafe { SHBindToParent(full_pidl, Some(&mut child_pidl)) }
                .map_err(|e| format!("Failed to bind parent shell folder: {e}"))?;
        if child_pidl.is_null() {
            return Err("SHBindToParent returned a null child PIDL".to_string());
        }

        let child_slice = [child_pidl as *const ITEMIDLIST];
        let context_menu: IContextMenu =
            unsafe { parent_folder.GetUIObjectOf(helper_hwnd, &child_slice, None) }
                .map_err(|e| format!("Failed to query IContextMenu: {e}"))?;

        let cm2 = context_menu.cast::<IContextMenu2>().ok();
        let cm3 = context_menu.cast::<IContextMenu3>().ok();

        let hmenu = unsafe { CreatePopupMenu() }
            .map_err(|e| format!("Failed to create Win32 popup menu: {e}"))?;
        let menu_guard = MenuGuard(hmenu);

        unsafe {
            context_menu.QueryContextMenu(
                hmenu,
                0,
                CMD_ID_FIRST,
                CMD_ID_LAST,
                CMF_NORMAL | CMF_EXPLORE,
            )
        }
        .map_err(|e| format!("QueryContextMenu failed: {e}"))?;

        // Insert BoughByte actions at the very top of the menu above a clean separator.
        let mut insert_pos = 0u32;
        if is_dir {
            insert_menu_string(
                hmenu,
                insert_pos,
                CMD_RESCAN_FOLDER,
                "Resync Folder in BoughByte",
            )?;
            insert_pos += 1;
        }
        insert_menu_string(hmenu, insert_pos, CMD_ASK_AI, "Ask AI: What is this?")?;
        insert_pos += 1;
        insert_menu_string(hmenu, insert_pos, CMD_COPY_FULL_PATH, "Copy Full Path")?;
        insert_pos += 1;
        insert_menu_separator(hmenu, insert_pos)?;

        Ok(PopulatedMenu {
            context_menu,
            cm2,
            cm3,
            hmenu: menu_guard,
            _pidl_guard: pidl_guard,
        })
    }

    fn populate_native_menu_multi(
        helper_hwnd: HWND,
        paths: &[PathBuf],
    ) -> Result<PopulatedMultiMenu, String> {
        if paths.is_empty() {
            return Err("No paths supplied for multi-item context menu".to_string());
        }

        let mut pidl_guards: Vec<PidlGuard> = Vec::with_capacity(paths.len());
        let mut child_pidls: Vec<*const ITEMIDLIST> = Vec::with_capacity(paths.len());
        let mut parent_folder: Option<IShellFolder> = None;

        for path in paths {
            let wide_path = to_wide_null(path.as_os_str());
            let mut full_pidl: *mut ITEMIDLIST = std::ptr::null_mut();
            unsafe {
                SHParseDisplayName(PCWSTR(wide_path.as_ptr()), None, &mut full_pidl, 0, None)
            }
            .map_err(|e| {
                format!(
                    "Failed to resolve Windows shell item for '{}': {e}",
                    path.display()
                )
            })?;
            pidl_guards.push(PidlGuard(full_pidl));

            // `child_pidl` points inside `full_pidl` (kept alive by `pidl_guards`).
            let mut child_pidl: *mut ITEMIDLIST = std::ptr::null_mut();
            let folder: IShellFolder = unsafe { SHBindToParent(full_pidl, Some(&mut child_pidl)) }
                .map_err(|e| format!("Failed to bind parent shell folder: {e}"))?;
            if child_pidl.is_null() {
                return Err("SHBindToParent returned a null child PIDL".to_string());
            }
            if parent_folder.is_none() {
                parent_folder = Some(folder);
            }
            child_pidls.push(child_pidl as *const ITEMIDLIST);
        }

        let parent_folder =
            parent_folder.ok_or_else(|| "Failed to resolve parent shell folder".to_string())?;
        let context_menu: IContextMenu =
            unsafe { parent_folder.GetUIObjectOf(helper_hwnd, &child_pidls, None) }
                .map_err(|e| format!("Failed to query multi-item IContextMenu: {e}"))?;

        let cm2 = context_menu.cast::<IContextMenu2>().ok();
        let cm3 = context_menu.cast::<IContextMenu3>().ok();

        let hmenu = unsafe { CreatePopupMenu() }
            .map_err(|e| format!("Failed to create Win32 popup menu: {e}"))?;
        let menu_guard = MenuGuard(hmenu);

        unsafe {
            context_menu.QueryContextMenu(
                hmenu,
                0,
                CMD_ID_FIRST,
                CMD_ID_LAST,
                CMF_NORMAL | CMF_EXPLORE,
            )
        }
        .map_err(|e| format!("QueryContextMenu failed for multi-selection: {e}"))?;

        let copy_label = if paths.len() == 1 {
            "Copy Full Path".to_string()
        } else {
            format!("Copy {} Paths", paths.len())
        };
        insert_menu_string(hmenu, 0, CMD_COPY_FULL_PATH, &copy_label)?;
        insert_menu_separator(hmenu, 1)?;

        Ok(PopulatedMultiMenu {
            context_menu,
            cm2,
            cm3,
            hmenu: menu_guard,
            _pidl_guards: pidl_guards,
        })
    }

    fn show_native_context_menu_multi_sta(paths: &[PathBuf]) -> Result<MultiMenuResult, String> {
        let _ole = OleGuard::init()?;

        let dark_mode = NATIVE_MENU_DARK_MODE.load(Ordering::SeqCst);
        apply_app_menu_theme(dark_mode);

        let hmodule = unsafe { GetModuleHandleW(None) }
            .map_err(|e| format!("Failed to obtain module handle: {e}"))?;
        let hinstance = HINSTANCE::from(hmodule);
        ensure_helper_window_class(hinstance)?;

        let owner_hwnd = current_process_foreground_hwnd();

        let helper_hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                HELPER_CLASS_NAME,
                w!("BoughByte Context Menu"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                HWND::default(),
                HMENU::default(),
                hinstance,
                None,
            )
        }
        .map_err(|e| format!("Failed to create context menu helper window: {e}"))?;
        let _window_guard = WindowGuard(helper_hwnd);

        apply_window_menu_theme(helper_hwnd, dark_mode);

        let mut pt = POINT::default();
        unsafe { GetCursorPos(&mut pt) }
            .map_err(|e| format!("Failed to get cursor position: {e}"))?;

        let flags = (TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN).0;

        // Same parent folder -> real native Windows Explorer multi-item IContextMenu!
        if let Some(parent_dir) = shared_parent_folder(paths) {
            let populated = populate_native_menu_multi(helper_hwnd, paths)?;
            let hmenu = populated.hmenu.0;

            let handler_state = MenuHandlerState {
                cm2: populated.cm2,
                cm3: populated.cm3,
            };
            unsafe {
                SetWindowLongPtrW(
                    helper_hwnd,
                    GWLP_USERDATA,
                    (&handler_state as *const MenuHandlerState) as isize,
                );
            }
            let user_data_guard = WindowUserDataGuard(helper_hwnd);

            let _ = unsafe { SetForegroundWindow(helper_hwnd) };
            let selected_raw =
                unsafe { TrackPopupMenuEx(hmenu, flags, pt.x, pt.y, helper_hwnd, None) };
            let _ = unsafe { PostMessageW(helper_hwnd, WM_NULL, WPARAM(0), LPARAM(0)) };

            drop(user_data_guard);
            drop(handler_state);

            let selected_id = selected_raw.0 as u32;
            return match selected_id {
                0 => Ok(MultiMenuResult::Cancelled),
                CMD_COPY_FULL_PATH => Ok(MultiMenuResult::CopyAllPaths),
                id if (CMD_ID_FIRST..=CMD_ID_LAST).contains(&id) => {
                    let offset = (id - CMD_ID_FIRST) as usize;
                    // Route Windows Shell "Delete" through BoughByte's gentle non-freezing in-app deleter!
                    if is_shell_delete_verb(&populated.context_menu, offset) {
                        return Ok(MultiMenuResult::DeleteAllToRecycleBin);
                    }
                    let parent_dir_w = if parent_dir.as_os_str().is_empty() {
                        None
                    } else {
                        Some(to_wide_null(parent_dir.as_os_str()))
                    };
                    let parent_dir_a = {
                        let s = parent_dir.to_string_lossy();
                        if s.is_empty() {
                            None
                        } else {
                            Some(s.bytes().chain(std::iter::once(0)).collect::<Vec<u8>>())
                        }
                    };

                    let ici = CMINVOKECOMMANDINFOEX {
                        cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                        fMask: SEE_MASK_UNICODE | CMIC_MASK_PTINVOKE,
                        hwnd: owner_hwnd,
                        lpVerb: PCSTR(offset as *const u8),
                        lpVerbW: PCWSTR(offset as *const u16),
                        lpDirectory: parent_dir_a
                            .as_ref()
                            .map_or(PCSTR::null(), |v| PCSTR(v.as_ptr())),
                        lpDirectoryW: parent_dir_w
                            .as_ref()
                            .map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr())),
                        nShow: SW_SHOWNORMAL.0,
                        ptInvoke: pt,
                        ..Default::default()
                    };

                    match unsafe {
                        populated.context_menu.InvokeCommand(
                            (&ici as *const CMINVOKECOMMANDINFOEX).cast::<CMINVOKECOMMANDINFO>(),
                        )
                    } {
                        Ok(()) => {
                            std::thread::sleep(Duration::from_millis(80));
                            let removed_paths: Vec<PathBuf> =
                                paths.iter().filter(|p| !p.exists()).cloned().collect();
                            Ok(MultiMenuResult::ShellCommandInvoked { removed_paths })
                        }
                        Err(err) => {
                            if err.code() == ERROR_CANCELLED.to_hresult() {
                                Ok(MultiMenuResult::Cancelled)
                            } else {
                                Err(format!("Shell command invocation failed: {err}"))
                            }
                        }
                    }
                }
                _ => Ok(MultiMenuResult::Cancelled),
            };
        }

        // Cross-folder selection -> Dark-Mode-themed native Win32 popup menu!
        let hmenu = unsafe { CreatePopupMenu() }
            .map_err(|e| format!("Failed to create Win32 cross-folder popup menu: {e}"))?;
        let menu_guard = MenuGuard(hmenu);

        let n = paths.len();
        insert_menu_string(
            hmenu,
            0,
            CMD_MULTI_DELETE,
            &format!("Move {n} items to Recycle Bin"),
        )?;
        insert_menu_string(hmenu, 1, CMD_COPY_FULL_PATH, &format!("Copy {n} Paths"))?;
        insert_menu_separator(hmenu, 2)?;
        insert_menu_string(hmenu, 3, CMD_MULTI_OPEN_PARENT, "Open Containing Folder")?;

        let _ = unsafe { SetForegroundWindow(helper_hwnd) };
        let selected_raw = unsafe { TrackPopupMenuEx(hmenu, flags, pt.x, pt.y, helper_hwnd, None) };
        let _ = unsafe { PostMessageW(helper_hwnd, WM_NULL, WPARAM(0), LPARAM(0)) };
        drop(menu_guard);

        match selected_raw.0 as u32 {
            CMD_MULTI_DELETE => Ok(MultiMenuResult::DeleteAllToRecycleBin),
            CMD_COPY_FULL_PATH => Ok(MultiMenuResult::CopyAllPaths),
            CMD_MULTI_OPEN_PARENT => {
                if let Some(first) = paths.first() {
                    let _ = crate::scanner::shell::open_in_explorer(first);
                }
                Ok(MultiMenuResult::Cancelled)
            }
            _ => Ok(MultiMenuResult::Cancelled),
        }
    }

    fn show_native_context_menu_sta(path: &Path, is_dir: bool) -> Result<NativeMenuResult, String> {
        let _ole = OleGuard::init()?;

        let dark_mode = NATIVE_MENU_DARK_MODE.load(Ordering::SeqCst);
        apply_app_menu_theme(dark_mode);

        let hmodule = unsafe { GetModuleHandleW(None) }
            .map_err(|e| format!("Failed to obtain module handle: {e}"))?;
        let hinstance = HINSTANCE::from(hmodule);
        ensure_helper_window_class(hinstance)?;

        // Capture BoughByte's active window (if it belongs to this process) BEFORE activating
        // our temporary helper window, so modeless shell dialogs (e.g. Properties) remain alive
        // after the helper window is destroyed.
        let owner_hwnd = current_process_foreground_hwnd();

        let helper_hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                HELPER_CLASS_NAME,
                w!("BoughByte Context Menu"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                HWND::default(),
                HMENU::default(),
                hinstance,
                None,
            )
        }
        .map_err(|e| format!("Failed to create context menu helper window: {e}"))?;
        let _window_guard = WindowGuard(helper_hwnd);

        apply_window_menu_theme(helper_hwnd, dark_mode);

        let populated = populate_native_menu(helper_hwnd, path, is_dir)?;
        let hmenu = populated.hmenu.0;

        let mut pt = POINT::default();
        unsafe { GetCursorPos(&mut pt) }
            .map_err(|e| format!("Failed to get cursor position: {e}"))?;

        let handler_state = MenuHandlerState {
            cm2: populated.cm2,
            cm3: populated.cm3,
        };
        unsafe {
            SetWindowLongPtrW(
                helper_hwnd,
                GWLP_USERDATA,
                (&handler_state as *const MenuHandlerState) as isize,
            );
        }
        let user_data_guard = WindowUserDataGuard(helper_hwnd);

        // Required by Win32 TrackPopupMenuEx so clicking outside the menu dismisses it immediately.
        let _ = unsafe { SetForegroundWindow(helper_hwnd) };

        let flags = (TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN).0;
        let selected_raw = unsafe { TrackPopupMenuEx(hmenu, flags, pt.x, pt.y, helper_hwnd, None) };
        let _ = unsafe { PostMessageW(helper_hwnd, WM_NULL, WPARAM(0), LPARAM(0)) };

        // Clear GWLP_USERDATA before invoking or dropping `handler_state`.
        drop(user_data_guard);
        drop(handler_state);

        let selected_id = selected_raw.0 as u32;
        match selected_id {
            0 => Ok(NativeMenuResult::Cancelled),
            CMD_RESCAN_FOLDER => Ok(NativeMenuResult::Custom(BoughByteMenuAction::RescanFolder)),
            CMD_FOCUS_TREEMAP => Ok(NativeMenuResult::Custom(
                BoughByteMenuAction::FocusInTreemap,
            )),
            CMD_ASK_AI => Ok(NativeMenuResult::Custom(BoughByteMenuAction::AskAi)),
            CMD_COPY_FULL_PATH => Ok(NativeMenuResult::Custom(BoughByteMenuAction::CopyFullPath)),
            id if (CMD_ID_FIRST..=CMD_ID_LAST).contains(&id) => {
                let offset = (id - CMD_ID_FIRST) as usize;
                // Route Windows Shell "Delete" through BoughByte's gentle non-freezing in-app deleter!
                if is_shell_delete_verb(&populated.context_menu, offset) {
                    return Ok(NativeMenuResult::Custom(BoughByteMenuAction::Delete));
                }
                let parent_dir_w = path.parent().and_then(|p| {
                    if p.as_os_str().is_empty() {
                        None
                    } else {
                        Some(to_wide_null(p.as_os_str()))
                    }
                });
                let parent_dir_a = path.parent().and_then(|p| {
                    let s = p.to_string_lossy();
                    if s.is_empty() {
                        None
                    } else {
                        Some(s.bytes().chain(std::iter::once(0)).collect::<Vec<u8>>())
                    }
                });

                let ici = CMINVOKECOMMANDINFOEX {
                    cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                    fMask: SEE_MASK_UNICODE | CMIC_MASK_PTINVOKE,
                    hwnd: owner_hwnd,
                    lpVerb: PCSTR(offset as *const u8),
                    lpVerbW: PCWSTR(offset as *const u16),
                    lpDirectory: parent_dir_a
                        .as_ref()
                        .map_or(PCSTR::null(), |v| PCSTR(v.as_ptr())),
                    lpDirectoryW: parent_dir_w
                        .as_ref()
                        .map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr())),
                    nShow: SW_SHOWNORMAL.0,
                    ptInvoke: pt,
                    ..Default::default()
                };

                match unsafe {
                    populated.context_menu.InvokeCommand(
                        (&ici as *const CMINVOKECOMMANDINFOEX).cast::<CMINVOKECOMMANDINFO>(),
                    )
                } {
                    Ok(()) => {
                        // Brief settle window so asynchronous shell operations (like Recycle Bin delete)
                        // reflect accurately in `path.exists()`.
                        std::thread::sleep(Duration::from_millis(60));
                        let path_exists_after = path.exists();
                        Ok(NativeMenuResult::ShellCommandInvoked { path_exists_after })
                    }
                    Err(err) => {
                        if err.code() == ERROR_CANCELLED.to_hresult() {
                            Ok(NativeMenuResult::Cancelled)
                        } else {
                            Err(format!("Shell command invocation failed: {err}"))
                        }
                    }
                }
            }
            _ => Ok(NativeMenuResult::Cancelled),
        }
    }

    fn set_reg_sz(hkey: HKEY, name: Option<&str>, value: &str) -> Result<(), String> {
        let name_wide = name.map(str_to_wide_null);
        let name_ptr = name_wide
            .as_ref()
            .map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr()));

        let value_wide = str_to_wide_null(value);
        let bytes: &[u8] = unsafe {
            std::slice::from_raw_parts(value_wide.as_ptr().cast::<u8>(), value_wide.len() * 2)
        };

        let status = unsafe { RegSetValueExW(hkey, name_ptr, 0, REG_SZ, Some(bytes)) };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(format!(
                "RegSetValueExW failed for '{}': code {}",
                name.unwrap_or("(Default)"),
                status.0
            ))
        }
    }

    fn read_reg_sz(hkey: HKEY, name: Option<&str>) -> Option<String> {
        let name_wide = name.map(str_to_wide_null);
        let name_ptr = name_wide
            .as_ref()
            .map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr()));

        let mut val_type = REG_VALUE_TYPE::default();
        let mut byte_len = 0u32;
        let query_len = unsafe {
            RegQueryValueExW(
                hkey,
                name_ptr,
                None,
                Some(&mut val_type),
                None,
                Some(&mut byte_len),
            )
        };
        if query_len != ERROR_SUCCESS || val_type != REG_SZ || byte_len == 0 {
            return None;
        }

        let mut buf = vec![0u8; byte_len as usize];
        let query_val = unsafe {
            RegQueryValueExW(
                hkey,
                name_ptr,
                None,
                Some(&mut val_type),
                Some(buf.as_mut_ptr()),
                Some(&mut byte_len),
            )
        };
        if query_val != ERROR_SUCCESS || val_type != REG_SZ {
            return None;
        }

        let actual_len = (byte_len as usize).min(buf.len());
        let u16_len = actual_len / 2;
        let (chunks, _) = buf[..u16_len * 2].as_chunks::<2>();
        let mut wide = Vec::with_capacity(chunks.len());
        for &chunk in chunks {
            wide.push(u16::from_le_bytes(chunk));
        }
        let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
        Some(String::from_utf16_lossy(&wide[..end]))
    }

    fn create_reg_key(parent: HKEY, subkey: &str) -> Result<RegKeyGuard, String> {
        let subkey_wide = str_to_wide_null(subkey);
        let mut out_key = HKEY::default();
        let status = unsafe {
            RegCreateKeyExW(
                parent,
                PCWSTR(subkey_wide.as_ptr()),
                0,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                None,
                &mut out_key,
                None,
            )
        };
        if status == ERROR_SUCCESS {
            Ok(RegKeyGuard(out_key))
        } else {
            Err(format!(
                "Failed to create registry key '{subkey}': code {}",
                status.0
            ))
        }
    }

    fn open_reg_key_read(parent: HKEY, subkey: &str) -> Option<RegKeyGuard> {
        let subkey_wide = str_to_wide_null(subkey);
        let mut out_key = HKEY::default();
        let status = unsafe {
            RegOpenKeyExW(
                parent,
                PCWSTR(subkey_wide.as_ptr()),
                0,
                KEY_READ,
                &mut out_key,
            )
        };
        if status == ERROR_SUCCESS {
            Some(RegKeyGuard(out_key))
        } else {
            None
        }
    }

    fn delete_reg_tree_if_exists(parent: HKEY, subkey: &str) -> Result<(), String> {
        let subkey_wide = str_to_wide_null(subkey);
        let status: WIN32_ERROR = unsafe { RegDeleteTreeW(parent, PCWSTR(subkey_wide.as_ptr())) };
        if status == ERROR_SUCCESS
            || status == ERROR_FILE_NOT_FOUND
            || status == ERROR_PATH_NOT_FOUND
        {
            Ok(())
        } else {
            Err(format!(
                "Failed to remove registry key '{subkey}': code {}",
                status.0
            ))
        }
    }

    pub fn register_explorer_context_menu() -> Result<(), String> {
        let exe = std::env::current_exe()
            .map_err(|e| format!("Failed to determine current executable path: {e}"))?;
        let icon_value = format_explorer_icon_value(&exe);

        for spec in EXPLORER_MENU_SPECS {
            let root_key = create_reg_key(HKEY_CURRENT_USER, spec.key_path)?;
            set_reg_sz(root_key.0, None, EXPLORER_MENU_LABEL)?;
            set_reg_sz(root_key.0, Some("Icon"), &icon_value)?;

            let cmd_key = create_reg_key(root_key.0, "command")?;
            let cmd_value = format_explorer_command_value(&exe, spec.command_arg);
            set_reg_sz(cmd_key.0, None, &cmd_value)?;
        }

        Ok(())
    }

    pub fn unregister_explorer_context_menu() -> Result<(), String> {
        for spec in EXPLORER_MENU_SPECS {
            delete_reg_tree_if_exists(HKEY_CURRENT_USER, spec.key_path)?;
        }
        Ok(())
    }

    pub fn is_explorer_context_menu_registered() -> bool {
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        let expected_icon = format_explorer_icon_value(&exe);

        for spec in EXPLORER_MENU_SPECS {
            let Some(root_key) = open_reg_key_read(HKEY_CURRENT_USER, spec.key_path) else {
                return false;
            };
            let Some(label) = read_reg_sz(root_key.0, None) else {
                return false;
            };
            if label != EXPLORER_MENU_LABEL {
                return false;
            }
            let Some(icon) = read_reg_sz(root_key.0, Some("Icon")) else {
                return false;
            };
            if !icon.eq_ignore_ascii_case(&expected_icon) {
                return false;
            }
            let Some(cmd_key) = open_reg_key_read(root_key.0, "command") else {
                return false;
            };
            let Some(cmd) = read_reg_sz(cmd_key.0, None) else {
                return false;
            };
            let expected_cmd = format_explorer_command_value(&exe, spec.command_arg);
            if !cmd.eq_ignore_ascii_case(&expected_cmd) {
                return false;
            }
        }

        true
    }

    #[cfg(test)]
    pub(crate) fn test_populate_native_menu_count(
        path: &Path,
        is_dir: bool,
    ) -> Result<i32, String> {
        use windows::Win32::UI::WindowsAndMessaging::GetMenuItemCount;

        let target = normalize_shell_path(path);
        let handle = std::thread::Builder::new()
            .name("boughbyte-ctx-test".to_string())
            .spawn(move || -> Result<i32, String> {
                let _ole = OleGuard::init()?;
                let hmodule = unsafe { GetModuleHandleW(None) }
                    .map_err(|e| format!("GetModuleHandleW failed: {e}"))?;
                let hinstance = HINSTANCE::from(hmodule);
                ensure_helper_window_class(hinstance)?;
                let helper_hwnd = unsafe {
                    CreateWindowExW(
                        WS_EX_TOOLWINDOW,
                        HELPER_CLASS_NAME,
                        w!("BoughByte Context Menu Test"),
                        WS_POPUP,
                        0,
                        0,
                        0,
                        0,
                        HWND::default(),
                        HMENU::default(),
                        hinstance,
                        None,
                    )
                }
                .map_err(|e| format!("CreateWindowExW failed: {e}"))?;
                let _window_guard = WindowGuard(helper_hwnd);
                let populated = populate_native_menu(helper_hwnd, &target, is_dir)?;
                let count = unsafe { GetMenuItemCount(populated.hmenu.0) };
                Ok(count)
            })
            .map_err(|e| format!("spawn failed: {e}"))?;

        handle
            .join()
            .map_err(|_| "test thread panicked".to_string())?
    }

    #[cfg(test)]
    pub(crate) fn test_populate_native_menu_multi_count(paths: &[PathBuf]) -> Result<i32, String> {
        use windows::Win32::UI::WindowsAndMessaging::GetMenuItemCount;

        let targets: Vec<PathBuf> = paths.iter().map(|p| normalize_shell_path(p)).collect();
        let handle = std::thread::Builder::new()
            .name("boughbyte-ctx-multi-test".to_string())
            .spawn(move || -> Result<i32, String> {
                let _ole = OleGuard::init()?;
                let hmodule = unsafe { GetModuleHandleW(None) }
                    .map_err(|e| format!("GetModuleHandleW failed: {e}"))?;
                let hinstance = HINSTANCE::from(hmodule);
                ensure_helper_window_class(hinstance)?;
                let helper_hwnd = unsafe {
                    CreateWindowExW(
                        WS_EX_TOOLWINDOW,
                        HELPER_CLASS_NAME,
                        w!("BoughByte Multi Context Menu Test"),
                        WS_POPUP,
                        0,
                        0,
                        0,
                        0,
                        HWND::default(),
                        HMENU::default(),
                        hinstance,
                        None,
                    )
                }
                .map_err(|e| format!("CreateWindowExW failed: {e}"))?;
                let _window_guard = WindowGuard(helper_hwnd);
                let populated = populate_native_menu_multi(helper_hwnd, &targets)?;
                let count = unsafe { GetMenuItemCount(populated.hmenu.0) };
                Ok(count)
            })
            .map_err(|e| format!("spawn failed: {e}"))?;

        handle
            .join()
            .map_err(|_| "multi test thread panicked".to_string())?
    }

    #[cfg(test)]
    pub(crate) fn test_hkcu_roundtrip_isolated() -> Result<(), String> {
        let subkey = format!(r"Software\BoughByteTest_{}", std::process::id());
        struct Cleanup(String);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = delete_reg_tree_if_exists(HKEY_CURRENT_USER, &self.0);
            }
        }
        let _cleanup = Cleanup(subkey.clone());

        {
            let root = create_reg_key(HKEY_CURRENT_USER, &subkey)?;
            set_reg_sz(root.0, None, EXPLORER_MENU_LABEL)?;
            set_reg_sz(root.0, Some("Icon"), r"C:\Temp\boughbyte.exe,0")?;
            let cmd = create_reg_key(root.0, "command")?;
            set_reg_sz(cmd.0, None, "\"C:\\Temp\\boughbyte.exe\" \"%1\"")?;
        }

        {
            let root = open_reg_key_read(HKEY_CURRENT_USER, &subkey)
                .ok_or_else(|| "Failed to reopen temp registry key".to_string())?;
            assert_eq!(
                read_reg_sz(root.0, None).as_deref(),
                Some(EXPLORER_MENU_LABEL)
            );
            assert_eq!(
                read_reg_sz(root.0, Some("Icon")).as_deref(),
                Some(r"C:\Temp\boughbyte.exe,0")
            );
            let cmd = open_reg_key_read(root.0, "command")
                .ok_or_else(|| "Failed to reopen temp command key".to_string())?;
            assert_eq!(
                read_reg_sz(cmd.0, None).as_deref(),
                Some("\"C:\\Temp\\boughbyte.exe\" \"%1\"")
            );
        }

        delete_reg_tree_if_exists(HKEY_CURRENT_USER, &subkey)?;
        assert!(open_reg_key_read(HKEY_CURRENT_USER, &subkey).is_none());
        // Deleting a missing tree must be idempotent.
        delete_reg_tree_if_exists(HKEY_CURRENT_USER, &subkey)?;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn test_dark_mode_uxtheme_roundtrip() -> Result<(), String> {
        let apis = native_theme_apis();
        if apis.set_preferred_app_mode.is_none() || apis.flush_menu_themes.is_none() {
            return Err("uxtheme.dll dark-mode ordinals (135/136) unavailable".to_string());
        }

        let handle = std::thread::Builder::new()
            .name("boughbyte-ctx-theme-test".to_string())
            .spawn(move || -> Result<(), String> {
                let hmodule = unsafe { GetModuleHandleW(None) }
                    .map_err(|e| format!("GetModuleHandleW failed: {e}"))?;
                let hinstance = HINSTANCE::from(hmodule);
                ensure_helper_window_class(hinstance)?;

                let helper_hwnd = unsafe {
                    CreateWindowExW(
                        WS_EX_TOOLWINDOW,
                        HELPER_CLASS_NAME,
                        w!("BoughByte Context Menu Theme Test"),
                        WS_POPUP,
                        0,
                        0,
                        0,
                        0,
                        HWND::default(),
                        HMENU::default(),
                        hinstance,
                        None,
                    )
                }
                .map_err(|e| format!("CreateWindowExW failed: {e}"))?;
                let _window_guard = WindowGuard(helper_hwnd);

                apply_window_menu_theme(helper_hwnd, true);
                apply_window_menu_theme(helper_hwnd, false);
                apply_window_menu_theme(helper_hwnd, true);
                Ok(())
            })
            .map_err(|e| format!("spawn failed: {e}"))?;

        handle
            .join()
            .map_err(|_| "theme test thread panicked".to_string())?
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub(super) fn apply_app_menu_theme(_dark: bool) {}

    pub fn show_native_context_menu(
        _path: &Path,
        _is_dir: bool,
    ) -> Result<NativeMenuResult, String> {
        Err("Native Windows context menu is only supported on Windows".to_string())
    }

    pub fn show_native_context_menu_multi(_paths: &[PathBuf]) -> Result<MultiMenuResult, String> {
        Err("Native Windows context menu is only supported on Windows".to_string())
    }

    pub fn register_explorer_context_menu() -> Result<(), String> {
        Err("Windows Explorer context menu integration is only supported on Windows".to_string())
    }

    pub fn unregister_explorer_context_menu() -> Result<(), String> {
        Err("Windows Explorer context menu integration is only supported on Windows".to_string())
    }

    pub fn is_explorer_context_menu_registered() -> bool {
        false
    }
}

/// Sets whether native Windows Shell context menus (`TrackPopupMenuEx`) render in Windows 10/11
/// Dark Mode (`true`) or Light Mode (`false`), immediately refreshing Win32 popup menu themes.
pub fn set_native_menu_dark_mode(dark: bool) {
    NATIVE_MENU_DARK_MODE.store(dark, Ordering::SeqCst);
    imp::apply_app_menu_theme(dark);
}

/// Shows the native Windows Explorer right-click shell context menu for `path` at the current
/// mouse cursor position, with BoughByte's custom actions cleanly inserted at the top.
pub fn show_native_context_menu(path: &Path, is_dir: bool) -> Result<NativeMenuResult, String> {
    imp::show_native_context_menu(path, is_dir)
}

/// Shows the native Windows Explorer right-click shell context menu for multiple `paths`.
/// - When all items share the same parent folder, binds all child PIDLs into one `IContextMenu`
///   so Windows Delete, Cut, Copy, 7-Zip, Compress to ZIP, and Properties operate on all N items.
/// - When items span multiple folders, presents a Dark-Mode-themed native Win32 popup menu with
///   Recycle Bin deletion, Copy N Paths, and Open Containing Folder.
pub fn show_native_context_menu_multi(paths: &[PathBuf]) -> Result<MultiMenuResult, String> {
    imp::show_native_context_menu_multi(paths)
}

/// Registers "Scan with BoughByte" with the executable's icon in HKCU Windows Explorer menus
/// (folders, folder backgrounds, drives, and files). Does not require Administrator privileges.
pub fn register_explorer_context_menu() -> Result<(), String> {
    imp::register_explorer_context_menu()
}

/// Removes all "Scan with BoughByte" HKCU Windows Explorer context menu entries.
pub fn unregister_explorer_context_menu() -> Result<(), String> {
    imp::unregister_explorer_context_menu()
}

/// Returns `true` only if all HKCU Explorer context menu entries exist and match the current executable path.
pub fn is_explorer_context_menu_registered() -> bool {
    imp::is_explorer_context_menu_registered()
}

/// Synchronizes the HKCU Windows Explorer context menu registration with `enabled`.
pub fn sync_explorer_context_menu(enabled: bool) -> Result<(), String> {
    if enabled {
        register_explorer_context_menu()
    } else {
        unregister_explorer_context_menu()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explorer_menu_specs_cover_all_four_hkcu_targets() {
        assert_eq!(EXPLORER_MENU_SPECS.len(), 4);
        assert_eq!(
            EXPLORER_MENU_SPECS[0].key_path,
            r"Software\Classes\Directory\shell\BoughByte"
        );
        assert_eq!(EXPLORER_MENU_SPECS[0].command_arg, "%1");

        assert_eq!(
            EXPLORER_MENU_SPECS[1].key_path,
            r"Software\Classes\Directory\Background\shell\BoughByte"
        );
        assert_eq!(EXPLORER_MENU_SPECS[1].command_arg, "%V");

        assert_eq!(
            EXPLORER_MENU_SPECS[2].key_path,
            r"Software\Classes\Drive\shell\BoughByte"
        );
        assert_eq!(EXPLORER_MENU_SPECS[2].command_arg, "%1");

        assert_eq!(
            EXPLORER_MENU_SPECS[3].key_path,
            r"Software\Classes\*\shell\BoughByte"
        );
        assert_eq!(EXPLORER_MENU_SPECS[3].command_arg, "%1");
    }

    #[test]
    fn format_icon_and_command_strip_extended_prefix_and_quote_spaces() {
        let exe = Path::new(r"\\?\C:\Program Files\BoughByte\boughbyte.exe");
        assert_eq!(
            format_explorer_icon_value(exe),
            r"C:\Program Files\BoughByte\boughbyte.exe,0"
        );
        assert_eq!(
            format_explorer_command_value(exe, "%1"),
            "\"C:\\Program Files\\BoughByte\\boughbyte.exe\" \"%1\""
        );
        assert_eq!(
            format_explorer_command_value(exe, "%V"),
            "\"C:\\Program Files\\BoughByte\\boughbyte.exe\" \"%V\""
        );
    }

    #[test]
    fn normalize_shell_path_handles_drives_unc_and_forward_slashes() {
        assert_eq!(normalize_shell_path(Path::new("C:")), PathBuf::from(r"C:\"));
        assert_eq!(
            normalize_shell_path(Path::new(r"\\?\C:\Users\Alice\Docs")),
            PathBuf::from(r"C:\Users\Alice\Docs")
        );
        assert_eq!(
            normalize_shell_path(Path::new(r"\\?\UNC\server\share\dir")),
            PathBuf::from(r"\\server\share\dir")
        );
        assert_eq!(
            normalize_shell_path(Path::new("D:/Games/Test")),
            PathBuf::from(r"D:\Games\Test")
        );
    }

    #[cfg(windows)]
    #[test]
    fn native_context_menu_populates_real_shell_items_for_dir_and_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file_path = dir.path().join("sample.txt");
        std::fs::write(&file_path, b"boughbyte").expect("write temp file");

        let dir_count = imp::test_populate_native_menu_count(dir.path(), true)
            .expect("populate dir context menu");
        // 3 custom items + 1 separator + Windows Explorer items
        assert!(
            dir_count > 4,
            "expected native directory menu items plus custom items, got {dir_count}"
        );

        let file_count = imp::test_populate_native_menu_count(&file_path, false)
            .expect("populate file context menu");
        // 1 custom item + 1 separator + Windows Explorer items
        assert!(
            file_count > 2,
            "expected native file menu items plus custom item, got {file_count}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn native_context_menu_multi_populates_real_shell_items_for_two_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file_a = dir.path().join("alpha.txt");
        let file_b = dir.path().join("beta.txt");
        std::fs::write(&file_a, b"alpha").expect("write alpha");
        std::fs::write(&file_b, b"beta").expect("write beta");

        let count = imp::test_populate_native_menu_multi_count(&[file_a, file_b])
            .expect("populate multi-item context menu");
        // 1 custom "Copy 2 Paths" + 1 separator + Windows Explorer multi-item shell commands
        assert!(
            count > 2,
            "expected multi-item native menu items plus custom item, got {count}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn hkcu_registry_helpers_roundtrip_on_isolated_temp_key() {
        imp::test_hkcu_roundtrip_isolated().expect("isolated HKCU roundtrip");
    }

    #[test]
    fn set_native_menu_dark_mode_toggles_state_and_invokes_win32_theme_apis() {
        set_native_menu_dark_mode(true);
        assert!(NATIVE_MENU_DARK_MODE.load(Ordering::SeqCst));

        set_native_menu_dark_mode(false);
        assert!(!NATIVE_MENU_DARK_MODE.load(Ordering::SeqCst));

        // Restore default dark mode so other tests observe dark mode.
        set_native_menu_dark_mode(true);
        assert!(NATIVE_MENU_DARK_MODE.load(Ordering::SeqCst));

        #[cfg(windows)]
        imp::test_dark_mode_uxtheme_roundtrip().expect("uxtheme dark-mode API roundtrip");
    }
}
