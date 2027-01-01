#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod ui;

use std::path::PathBuf;
use ui::{AppSettings, BoughByteApp};

#[derive(Debug, PartialEq, Eq)]
struct CliArgs {
    target_path: Option<PathBuf>,
    no_auto_elevate: bool,
    apply_setup: bool,
    always_admin: Option<bool>,
    context_menu: Option<bool>,
    elevated_delete_list: Option<PathBuf>,
}

fn parse_bool_flag(val: &str) -> Option<bool> {
    if val.eq_ignore_ascii_case("true") || val == "1" {
        Some(true)
    } else if val.eq_ignore_ascii_case("false") || val == "0" {
        Some(false)
    } else {
        None
    }
}

fn normalize_cli_target_arg(arg: std::ffi::OsString) -> PathBuf {
    let raw = arg.to_string_lossy();
    let trimmed = raw.trim().trim_matches('"');
    // When Windows Explorer invokes `"boughbyte.exe" "%1"` on a drive root like `C:\`,
    // `\"` escapes the closing quote so argv receives `C:"` -> after trimming `"`, restore `C:\`.
    if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
        return PathBuf::from(format!("{trimmed}\\"));
    }
    PathBuf::from(trimmed)
}

fn parse_cli_args_from<I, S>(args: I) -> CliArgs
where
    I: IntoIterator<Item = S>,
    S: Into<std::ffi::OsString>,
{
    let mut target_path: Option<PathBuf> = None;
    let mut no_auto_elevate = false;
    let mut apply_setup = false;
    let mut always_admin: Option<bool> = None;
    let mut context_menu: Option<bool> = None;
    let mut elevated_delete_list: Option<PathBuf> = None;
    let mut expect_elevated_list_path = false;

    for arg in args.into_iter().map(Into::into) {
        if expect_elevated_list_path {
            elevated_delete_list = Some(normalize_cli_target_arg(arg));
            expect_elevated_list_path = false;
            continue;
        }
        let lossy = arg.to_string_lossy();
        let trimmed = lossy.trim();
        if trimmed.eq_ignore_ascii_case("--no-auto-elevate") {
            no_auto_elevate = true;
        } else if trimmed.eq_ignore_ascii_case("--apply-setup") {
            apply_setup = true;
        } else if trimmed.eq_ignore_ascii_case("--elevated-delete-list") {
            expect_elevated_list_path = true;
        } else if let Some((k, v)) = trimmed.split_once('=') {
            if k.eq_ignore_ascii_case("--always-admin") {
                always_admin = parse_bool_flag(v);
            } else if k.eq_ignore_ascii_case("--context-menu") {
                context_menu = parse_bool_flag(v);
            } else if k.eq_ignore_ascii_case("--elevated-delete-list") {
                elevated_delete_list = Some(PathBuf::from(v.trim().trim_matches('"')));
            }
        } else if !trimmed.starts_with('-') && target_path.is_none() {
            let p = normalize_cli_target_arg(arg);
            if !p.as_os_str().is_empty() {
                target_path = Some(p);
            }
        }
    }

    CliArgs {
        target_path,
        no_auto_elevate,
        apply_setup,
        always_admin,
        context_menu,
        elevated_delete_list,
    }
}

fn apply_setup_options(cli: &CliArgs) {
    let mut settings = AppSettings::load();
    if let Some(always) = cli.always_admin {
        settings.always_run_as_admin = always;
        if always {
            settings.admin_prompt_dismissed = true;
        }
    }
    if let Some(ctx_menu) = cli.context_menu {
        settings.explorer_context_menu = ctx_menu;
        let _ = boughbyte::scanner::sync_explorer_context_menu(ctx_menu);
    }
    settings.save();
}

fn parse_cli_args() -> CliArgs {
    parse_cli_args_from(std::env::args_os().skip(1))
}

const LOGO_64_RGBA: &[u8] = include_bytes!("../assets/logo_64.rgba");

/// Loads the embedded 64x64 RGBA BoughByte brand icon for the native window & taskbar.
fn build_window_icon() -> egui::IconData {
    debug_assert_eq!(LOGO_64_RGBA.len(), 64 * 64 * 4);
    egui::IconData {
        rgba: LOGO_64_RGBA.to_vec(),
        width: 64,
        height: 64,
    }
}

fn main() -> eframe::Result<()> {
    let cli = parse_cli_args();

    // Silent setup mode invoked by Windows Setup installer to persist user choices cleanly
    // into %APPDATA%\BoughByte\settings.json without opening any GUI window.
    if cli.apply_setup {
        apply_setup_options(&cli);
        return Ok(());
    }

    // Silent elevated deletion helper mode invoked via UAC when the user clicks "Allow" on
    // protected items while running non-elevated. Runs with zero GUI/CMD window.
    if let Some(ref list_file) = cli.elevated_delete_list {
        let _ = boughbyte::scanner::run_elevated_delete_list_file(list_file);
        return Ok(());
    }

    let settings = AppSettings::load();

    // Auto-elevate seamlessly before opening the window if user chose "Always Run as Administrator".
    // If user declines UAC (`Ok(false)`), continue launching normally without nagging in a loop.
    if !boughbyte::scanner::is_elevated()
        && !cli.no_auto_elevate
        && settings.always_run_as_admin
        && let Ok(true) = boughbyte::scanner::relaunch_as_admin(cli.target_path.as_deref())
    {
        return Ok(());
    }

    let initial_window_size = settings.clamped_window_size();
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("BoughByte — Disk Space Analyzer")
            .with_inner_size(initial_window_size)
            .with_min_inner_size(AppSettings::MIN_WINDOW_SIZE)
            .with_icon(build_window_icon()),
        ..Default::default()
    };

    let initial_path = cli.target_path;
    eframe::run_native(
        "BoughByte",
        native_options,
        Box::new(move |cc| Ok(Box::new(BoughByteApp::new(&cc.egui_ctx, initial_path)))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_args_parse_target_and_no_auto_elevate_flag() {
        let empty = parse_cli_args_from(Vec::<&str>::new());
        assert_eq!(empty.target_path, None);
        assert!(!empty.no_auto_elevate);

        let with_path = parse_cli_args_from([r"C:\Program Files\Git"]);
        assert_eq!(
            with_path.target_path,
            Some(PathBuf::from(r"C:\Program Files\Git"))
        );
        assert!(!with_path.no_auto_elevate);

        let both = parse_cli_args_from(["--no-auto-elevate", r"D:\Data\report.csv"]);
        assert_eq!(both.target_path, Some(PathBuf::from(r"D:\Data\report.csv")));
        assert!(both.no_auto_elevate);

        // Windows Explorer `"%1"` on drive root `C:\` arrives as `C:"` due to `\"` escaping
        let explorer_drive = parse_cli_args_from([r#"C:""#]);
        assert_eq!(explorer_drive.target_path, Some(PathBuf::from(r"C:\")));
    }

    #[test]
    fn cli_args_parse_apply_setup_flags() {
        let setup = parse_cli_args_from([
            "--apply-setup",
            "--always-admin=true",
            "--context-menu=false",
        ]);
        assert!(setup.apply_setup);
        assert_eq!(setup.always_admin, Some(true));
        assert_eq!(setup.context_menu, Some(false));
        assert_eq!(setup.target_path, None);

        let setup_false = parse_cli_args_from([
            "--apply-setup",
            "--always-admin=false",
            "--context-menu=true",
        ]);
        assert!(setup_false.apply_setup);
        assert_eq!(setup_false.always_admin, Some(false));
        assert_eq!(setup_false.context_menu, Some(true));
    }
}
