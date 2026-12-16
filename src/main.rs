#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ui;

use std::path::PathBuf;
use ui::{AppSettings, BoughByteApp};

#[derive(Debug, PartialEq, Eq)]
struct CliArgs {
    target_path: Option<PathBuf>,
    no_auto_elevate: bool,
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

    for arg in args.into_iter().map(Into::into) {
        let lossy = arg.to_string_lossy();
        if lossy.eq_ignore_ascii_case("--no-auto-elevate") {
            no_auto_elevate = true;
        } else if !lossy.starts_with('-') && target_path.is_none() {
            let p = normalize_cli_target_arg(arg);
            if !p.as_os_str().is_empty() {
                target_path = Some(p);
            }
        }
    }

    CliArgs {
        target_path,
        no_auto_elevate,
    }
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

    // Auto-elevate seamlessly before opening the window if user chose "Always Run as Administrator".
    // If user declines UAC (`Ok(false)`), continue launching normally without nagging in a loop.
    if !boughbyte::scanner::is_elevated() && !cli.no_auto_elevate {
        let settings = AppSettings::load();
        if settings.always_run_as_admin
            && let Ok(true) = boughbyte::scanner::relaunch_as_admin(cli.target_path.as_deref())
        {
            return Ok(());
        }
    }

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("BoughByte — Disk Space Analyzer")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([920.0, 580.0])
            .with_icon(build_window_icon()),
        ..Default::default()
    };

    let initial_path = cli.target_path;
    eframe::run_native(
        "BoughByte",
        native_options,
        Box::new(move |_cc| Ok(Box::new(BoughByteApp::new(initial_path)))),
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
}
