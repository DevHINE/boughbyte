#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ui;

use std::path::PathBuf;
use ui::BoughByteApp;

fn parse_cli_target() -> Option<PathBuf> {
    std::env::args_os()
        .skip(1)
        .find(|arg| !arg.to_string_lossy().starts_with('-'))
        .map(PathBuf::from)
}

/// Generates a crisp 32×32 geometric RGBA window icon (slate rounded square + teal tree/branch emblem).
fn build_window_icon() -> egui::IconData {
    let size = 32usize;
    let mut rgba = vec![0u8; size * size * 4];

    let set_px = |buf: &mut [u8], x: usize, y: usize, col: [u8; 4]| {
        if x < size && y < size {
            let idx = (y * size + x) * 4;
            buf[idx..idx + 4].copy_from_slice(&col);
        }
    };

    let bg = [18u8, 24, 34, 255];
    let border = [56u8, 189, 248, 255];
    let accent = [56u8, 189, 248, 255];
    let bright = [186u8, 230, 253, 255];

    // Rounded background tile
    for y in 0..size {
        for x in 0..size {
            let dx = if x < 6 {
                6 - x
            } else if x >= size - 6 {
                x - (size - 7)
            } else {
                0
            };
            let dy = if y < 6 {
                6 - y
            } else if y >= size - 6 {
                y - (size - 7)
            } else {
                0
            };
            let dist2 = dx * dx + dy * dy;
            if dist2 <= 36 {
                let is_edge = x == 0 || y == 0 || x == size - 1 || y == size - 1 || dist2 >= 26;
                set_px(&mut rgba, x, y, if is_edge { border } else { bg });
            }
        }
    }

    // Vertical trunk
    for y in 7..25 {
        set_px(&mut rgba, 15, y, accent);
        set_px(&mut rgba, 16, y, accent);
    }

    // Left branch
    for i in 0..7 {
        set_px(&mut rgba, 15 - i, 18 - i, accent);
        set_px(&mut rgba, 14 - i, 18 - i, accent);
    }

    // Right branch
    for i in 0..8 {
        set_px(&mut rgba, 16 + i, 15 - i, bright);
        set_px(&mut rgba, 17 + i, 15 - i, bright);
    }

    // Leaf nodes
    for &(cx, cy) in &[(15usize, 7usize), (8, 11), (23, 8)] {
        for dy in 0..3 {
            for dx in 0..3 {
                set_px(&mut rgba, cx + dx - 1, cy + dy - 1, bright);
            }
        }
    }

    egui::IconData {
        rgba,
        width: size as u32,
        height: size as u32,
    }
}

fn main() -> eframe::Result<()> {
    let initial_path = parse_cli_target();

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("BoughByte — Disk Space Analyzer")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([920.0, 580.0])
            .with_icon(build_window_icon()),
        ..Default::default()
    };

    eframe::run_native(
        "BoughByte",
        native_options,
        Box::new(move |_cc| Ok(Box::new(BoughByteApp::new(initial_path)))),
    )
}
