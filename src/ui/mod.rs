pub mod charts;
pub mod status_bar;
pub mod theme;
pub mod toolbar;
pub mod tree_view;
pub mod treemap;
pub mod update_banner;

use crate::ui::charts::{
    ChartsAction, show_extensions_tab, show_file_ages_tab, show_top_files_tab,
};
use crate::ui::status_bar::{StatusBarAction, show_status_bar};
use crate::ui::theme::{Palette, ThemeMode, apply_theme, draw_progress_bar};
use crate::ui::toolbar::{ToolbarAction, show_toolbar};
use crate::ui::tree_view::{TreeAction, TreeViewState};
use crate::ui::treemap::{TreemapAction, TreemapView};
use crate::ui::update_banner::{UpdateBannerAction, UpdateBannerState};
use boughbyte::model::{
    DisplayMode, DriveInfo, NodeId, ScanProgress, ScanTree, SizeUnit, format_bytes,
};
use boughbyte::scanner;
use boughbyte::updater::{self, CURRENT_VERSION, UpdateInfo, UpdateStatus};
use egui::{
    Align, Color32, CornerRadius, Frame, Layout, Margin, Pos2, Rect, RichText, Sense, Stroke,
    StrokeKind, Ui, Vec2,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RightTab {
    Treemap,
    Extensions,
    TopFiles,
    FileAges,
}

impl RightTab {
    const ALL: [RightTab; 4] = [
        RightTab::Treemap,
        RightTab::Extensions,
        RightTab::TopFiles,
        RightTab::FileAges,
    ];

    fn label(self) -> &'static str {
        match self {
            RightTab::Treemap => "Treemap",
            RightTab::Extensions => "Extensions",
            RightTab::TopFiles => "Top 100 Files",
            RightTab::FileAges => "File Ages",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub theme: ThemeMode,
    pub unit: SizeUnit,
    pub display_mode: DisplayMode,
    pub recent_paths: Vec<String>,
    pub auto_check_updates: bool,
    pub group_files: bool,
    pub split_fraction: f32,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Dark,
            unit: SizeUnit::Auto,
            display_mode: DisplayMode::Allocated,
            recent_paths: Vec::new(),
            auto_check_updates: true,
            group_files: true,
            split_fraction: 0.56,
        }
    }
}

impl AppSettings {
    fn settings_path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("boughbyte").join("settings.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::settings_path() else {
            return Self::default();
        };
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(path) = Self::settings_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }

    fn push_recent(&mut self, path: &Path) {
        let s = path.to_string_lossy().to_string();
        if s.is_empty() {
            return;
        }
        self.recent_paths.retain(|p| !p.eq_ignore_ascii_case(&s));
        self.recent_paths.insert(0, s);
        self.recent_paths.truncate(10);
    }
}

struct ActiveScan {
    progress: Arc<ScanProgress>,
    rx: Receiver<Result<ScanTree, String>>,
}

enum UpdateEvent {
    CheckDone {
        result: Result<Option<UpdateInfo>, String>,
        manual: bool,
    },
    DownloadProgress {
        downloaded: u64,
        total: u64,
    },
    Installing,
    InstallDone(Result<(), String>),
}

struct PendingRecycle {
    node_id: NodeId,
    name: String,
    full_path: PathBuf,
    size: u64,
    is_dir: bool,
}

struct Toast {
    message: String,
    is_error: bool,
    expires_at: Instant,
}

pub struct BoughByteApp {
    settings: AppSettings,
    drives: Vec<DriveInfo>,
    is_elevated: bool,

    current_target: Option<PathBuf>,
    tree: Option<ScanTree>,
    tree_gen: u64,
    active_scan: Option<ActiveScan>,

    tree_view: TreeViewState,
    treemap: TreemapView,
    right_tab: RightTab,
    filter_text: String,

    update_status: UpdateStatus,
    update_banner: UpdateBannerState,
    update_rx: Option<Receiver<UpdateEvent>>,

    pending_recycle: Option<PendingRecycle>,
    toast: Option<Toast>,
    theme_applied: Option<ThemeMode>,
}

impl BoughByteApp {
    pub fn new(initial_path: Option<PathBuf>) -> Self {
        // Remove any leftover .old executable from a prior auto-update
        updater::cleanup_old_binary();

        let settings = AppSettings::load();
        let drives = scanner::list_drives();
        let is_elevated = scanner::is_elevated();

        let mut tree_view = TreeViewState::default();
        tree_view.group_files = settings.group_files;

        let mut app = Self {
            settings,
            drives,
            is_elevated,
            current_target: None,
            tree: None,
            tree_gen: 0,
            active_scan: None,
            tree_view,
            treemap: TreemapView::default(),
            right_tab: RightTab::Treemap,
            filter_text: String::new(),
            update_status: UpdateStatus::Idle,
            update_banner: UpdateBannerState::default(),
            update_rx: None,
            pending_recycle: None,
            toast: None,
            theme_applied: None,
        };

        if app.settings.auto_check_updates {
            app.start_update_check(false);
        }

        if let Some(path) = initial_path {
            app.start_scan(path);
        }

        app
    }

    fn show_toast(&mut self, message: impl Into<String>, is_error: bool) {
        self.toast = Some(Toast {
            message: message.into(),
            is_error,
            expires_at: Instant::now() + Duration::from_secs(4),
        });
    }

    fn start_scan(&mut self, path: PathBuf) {
        if let Some(active) = self.active_scan.take() {
            active.progress.cancel();
        }
        self.current_target = Some(path.clone());
        let progress = ScanProgress::new();
        let progress_thread = Arc::clone(&progress);
        let (tx, rx) = mpsc::channel();

        std::thread::spawn(move || {
            let res = scanner::scan_path(&path, progress_thread);
            let _ = tx.send(res);
        });

        self.active_scan = Some(ActiveScan { progress, rx });
    }

    fn stop_scan(&mut self) {
        if let Some(ref active) = self.active_scan {
            active.progress.cancel();
        }
    }

    fn poll_scan(&mut self) {
        let Some(ref active) = self.active_scan else {
            return;
        };
        match active.rx.try_recv() {
            Ok(Ok(mut tree)) => {
                self.active_scan = None;
                tree.sort_children(self.tree_view.sort_col, self.tree_view.sort_dir);
                let root = tree.root;
                let root_path = tree.root_path.clone();
                self.tree_view.reset_for_tree(&tree);
                self.treemap.reset(root);
                self.tree = Some(tree);
                self.tree_gen = self.tree_gen.wrapping_add(1);
                self.drives = scanner::list_drives();
                self.settings.push_recent(&root_path);
                self.settings.save();
            }
            Ok(Err(err)) => {
                self.active_scan = None;
                if !err.to_ascii_lowercase().contains("cancel") {
                    self.show_toast(format!("Scan failed: {err}"), true);
                } else {
                    self.show_toast("Scan stopped.", false);
                }
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.active_scan = None;
            }
        }
    }

    fn start_update_check(&mut self, manual: bool) {
        if matches!(
            self.update_status,
            UpdateStatus::Checking | UpdateStatus::Downloading { .. } | UpdateStatus::Installing
        ) {
            return;
        }
        self.update_status = UpdateStatus::Checking;
        if manual {
            self.update_banner.dismissed_tag = None;
            self.update_banner.show_up_to_date = true;
        }
        let (tx, rx) = mpsc::channel();
        self.update_rx = Some(rx);
        std::thread::spawn(move || {
            let result = updater::check_for_updates();
            let _ = tx.send(UpdateEvent::CheckDone { result, manual });
        });
    }

    fn start_update_install(&mut self, info: UpdateInfo) {
        self.update_status = UpdateStatus::Downloading {
            progress: 0.0,
            downloaded_bytes: 0,
            total_bytes: info.asset_size,
        };
        let (tx, rx) = mpsc::channel();
        self.update_rx = Some(rx);

        std::thread::spawn(move || {
            let tx_prog = tx.clone();
            let res = updater::download_and_apply_update(&info, |downloaded, total| {
                let _ = tx_prog.send(UpdateEvent::DownloadProgress { downloaded, total });
                if total > 0 && downloaded >= total {
                    let _ = tx_prog.send(UpdateEvent::Installing);
                }
            });
            let _ = tx.send(UpdateEvent::InstallDone(res));
        });
    }

    fn poll_updates(&mut self) {
        let Some(ref rx) = self.update_rx else {
            return;
        };
        let mut clear_rx = false;
        while let Ok(evt) = rx.try_recv() {
            match evt {
                UpdateEvent::CheckDone { result, manual } => {
                    clear_rx = true;
                    match result {
                        Ok(Some(info)) => {
                            self.update_status = UpdateStatus::Available(info);
                        }
                        Ok(None) => {
                            if manual {
                                self.update_status = UpdateStatus::UpToDate {
                                    current_version: CURRENT_VERSION.to_string(),
                                };
                                self.update_banner.show_up_to_date = true;
                            } else {
                                self.update_status = UpdateStatus::Idle;
                            }
                        }
                        Err(err) => {
                            if manual {
                                self.update_status = UpdateStatus::Error(err);
                            } else {
                                // Silent on automatic background check if offline
                                self.update_status = UpdateStatus::Idle;
                            }
                        }
                    }
                }
                UpdateEvent::DownloadProgress { downloaded, total } => {
                    let progress = if total > 0 {
                        (downloaded as f64 / total as f64).clamp(0.0, 1.0) as f32
                    } else {
                        0.0
                    };
                    self.update_status = UpdateStatus::Downloading {
                        progress,
                        downloaded_bytes: downloaded,
                        total_bytes: total,
                    };
                }
                UpdateEvent::Installing => {
                    self.update_status = UpdateStatus::Installing;
                }
                UpdateEvent::InstallDone(res) => {
                    clear_rx = true;
                    match res {
                        Ok(()) => {
                            // New process is already spawned by updater; exit cleanly now.
                            std::process::exit(0);
                        }
                        Err(err) => {
                            self.update_status = UpdateStatus::Error(err);
                        }
                    }
                }
            }
        }
        if clear_rx {
            self.update_rx = None;
        }
    }

    fn browse_and_scan(&mut self) {
        let mut dialog = rfd::FileDialog::new().set_title("Select folder to analyze");
        if let Some(ref cur) = self.current_target
            && cur.exists()
        {
            dialog = dialog.set_directory(cur);
        }
        if let Some(folder) = dialog.pick_folder() {
            self.start_scan(folder);
        }
    }

    fn export_tree(&mut self, is_json: bool) {
        let Some(ref tree) = self.tree else {
            return;
        };
        let target_node = self.tree_view.selected.unwrap_or(tree.root);
        let default_name = if is_json {
            "boughbyte-report.json"
        } else {
            "boughbyte-report.csv"
        };
        let (filter_name, ext) = if is_json {
            ("JSON Report", "json")
        } else {
            ("CSV Spreadsheet", "csv")
        };
        if let Some(dest) = rfd::FileDialog::new()
            .set_title("Export BoughByte Report")
            .set_file_name(default_name)
            .add_filter(filter_name, &[ext])
            .save_file()
        {
            let res = if is_json {
                scanner::export_json(tree, target_node, &dest)
            } else {
                scanner::export_csv(tree, target_node, &dest)
            };
            match res {
                Ok(()) => self.show_toast(format!("Exported to {}", dest.display()), false),
                Err(err) => self.show_toast(format!("Export failed: {err}"), true),
            }
        }
    }

    fn relaunch_as_admin(&mut self) {
        match scanner::relaunch_as_admin(self.current_target.as_deref()) {
            Ok(()) => std::process::exit(0),
            Err(err) => self.show_toast(format!("Elevation cancelled or failed: {err}"), true),
        }
    }

    fn open_node_in_explorer(&mut self, id: NodeId) {
        let Some(path) = self.tree.as_ref().map(|t| t.full_path(id)) else {
            return;
        };
        if let Err(err) = scanner::open_in_explorer(&path) {
            self.show_toast(format!("Could not open Explorer: {err}"), true);
        }
    }

    fn copy_node_path(&mut self, ctx: &egui::Context, id: NodeId) {
        let Some(path) = self.tree.as_ref().map(|t| t.full_path(id)) else {
            return;
        };
        let s = path.to_string_lossy().to_string();
        ctx.copy_text(s.clone());
        self.show_toast(format!("Copied: {s}"), false);
    }

    fn show_node_properties(&mut self, id: NodeId) {
        let Some(path) = self.tree.as_ref().map(|t| t.full_path(id)) else {
            return;
        };
        if let Err(err) = scanner::show_properties(&path) {
            self.show_toast(format!("Could not open Properties: {err}"), true);
        }
    }

    fn request_recycle_node(&mut self, id: NodeId) {
        let Some(ref tree) = self.tree else {
            return;
        };
        if id == tree.root {
            return;
        }
        let Some(node) = tree.get(id) else {
            return;
        };
        self.pending_recycle = Some(PendingRecycle {
            node_id: id,
            name: node.name.clone(),
            full_path: tree.full_path(id),
            size: node.allocated.max(node.size),
            is_dir: node.is_dir,
        });
    }

    fn execute_recycle(&mut self, req: PendingRecycle) {
        match scanner::move_to_recycle_bin(&req.full_path) {
            Ok(()) => {
                if let Some(ref mut tree) = self.tree {
                    let parent = tree.get(req.node_id).and_then(|n| n.parent);
                    tree.remove_node_from_tree(req.node_id);
                    tree.analytics = scanner::compute_analytics(tree);
                    self.tree_gen = self.tree_gen.wrapping_add(1);
                    if self.tree_view.selected == Some(req.node_id) {
                        self.tree_view.selected = parent.or(Some(tree.root));
                    }
                    if self.treemap.root_id == Some(req.node_id) {
                        self.treemap.set_root(parent.unwrap_or(tree.root));
                    }
                    self.tree_view.mark_dirty();
                    self.treemap.invalidate();
                }
                self.drives = scanner::list_drives();
                self.show_toast(format!("Moved '{}' to Recycle Bin", req.name), false);
            }
            Err(err) => {
                self.show_toast(format!("Recycle Bin failed: {err}"), true);
            }
        }
    }

    fn render_empty_dashboard(&mut self, ui: &mut Ui, palette: &Palette) {
        let mut scan_drive: Option<PathBuf> = None;
        let mut do_browse = false;

        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(36.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new("BoughByte Disk Space Analyzer")
                        .strong()
                        .size(22.0)
                        .color(palette.text_primary),
                );
                ui.add_space(4.0);
                let subtitle = if self.is_elevated {
                    "Administrator mode active — Direct NTFS MFT engine ready"
                } else {
                    "Select a drive or folder below to visualize disk space in seconds"
                };
                ui.label(
                    RichText::new(subtitle)
                        .size(13.0)
                        .color(palette.text_secondary),
                );
                ui.add_space(22.0);

                // Drive cards grid
                let max_row_w = ui.available_width().min(780.0);
                ui.allocate_ui(Vec2::new(max_row_w, 0.0), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(12.0, 12.0);
                        for drive in &self.drives {
                            if drive_card(ui, drive, palette) {
                                scan_drive = Some(drive.path.clone());
                            }
                        }
                    });
                });

                ui.add_space(20.0);

                let browse_btn = egui::Button::new(
                    RichText::new("Browse Folder...")
                        .strong()
                        .size(13.0)
                        .color(palette.accent_text),
                )
                .fill(palette.accent)
                .stroke(Stroke::NONE)
                .corner_radius(CornerRadius::same(6))
                .min_size(Vec2::new(160.0, 34.0));
                if ui.add(browse_btn).clicked() {
                    do_browse = true;
                }

                if !self.settings.recent_paths.is_empty() {
                    ui.add_space(24.0);
                    ui.label(
                        RichText::new("Recent Scans")
                            .strong()
                            .size(12.5)
                            .color(palette.text_secondary),
                    );
                    ui.add_space(6.0);
                    for recent in &self.settings.recent_paths {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(recent).size(12.0).color(palette.accent),
                                )
                                .frame(false),
                            )
                            .clicked()
                        {
                            scan_drive = Some(PathBuf::from(recent));
                        }
                    }
                }
            });
        });

        if let Some(p) = scan_drive {
            self.start_scan(p);
        } else if do_browse {
            self.browse_and_scan();
        }
    }

    fn render_recycle_modal(&mut self, ctx: &egui::Context, palette: &Palette) {
        let Some(ref pending) = self.pending_recycle else {
            return;
        };
        let mut confirm = false;
        let mut cancel = false;

        egui::Window::new("Move to Recycle Bin")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(Vec2::new(420.0, 0.0))
            .show(ctx, |ui| {
                ui.add_space(4.0);
                let kind = if pending.is_dir { "folder" } else { "file" };
                ui.label(
                    RichText::new(format!(
                        "Are you sure you want to move this {kind} to the Recycle Bin?"
                    ))
                    .size(13.0)
                    .color(palette.text_primary),
                );
                ui.add_space(8.0);
                Frame::NONE
                    .fill(palette.bg_input)
                    .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                    .corner_radius(CornerRadius::same(5))
                    .inner_margin(Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(&pending.name)
                                .strong()
                                .size(13.0)
                                .color(palette.text_primary),
                        );
                        ui.label(
                            RichText::new(pending.full_path.to_string_lossy())
                                .size(11.5)
                                .color(palette.text_muted),
                        );
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new(format!(
                                "Size: {}",
                                format_bytes(pending.size, self.settings.unit)
                            ))
                            .monospace()
                            .size(11.5)
                            .color(palette.text_secondary),
                        );
                    });

                ui.add_space(12.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let del_btn = egui::Button::new(
                        RichText::new("Move to Recycle Bin")
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(palette.danger)
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(5));
                    if ui.add(del_btn).clicked() {
                        confirm = true;
                    }
                    if ui.button("Cancel").clicked()
                        || ui.input(|i| i.key_pressed(egui::Key::Escape))
                    {
                        cancel = true;
                    }
                });
            });

        if confirm {
            if let Some(req) = self.pending_recycle.take() {
                self.execute_recycle(req);
            }
        } else if cancel {
            self.pending_recycle = None;
        }
    }

    fn render_toast(&mut self, ctx: &egui::Context, palette: &Palette) {
        let Some(ref toast) = self.toast else {
            return;
        };
        if Instant::now() >= toast.expires_at {
            self.toast = None;
            return;
        }

        let border = if toast.is_error {
            palette.danger
        } else {
            palette.accent
        };

        egui::Area::new(egui::Id::new("boughbyte_toast"))
            .anchor(egui::Align2::RIGHT_BOTTOM, Vec2::new(-14.0, -34.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(palette.bg_elevated)
                    .stroke(Stroke::new(1.0_f32, border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(12, 7))
                    .show(ui, |ui| {
                        ui.label(RichText::new(&toast.message).size(12.0).color(
                            if toast.is_error {
                                palette.danger
                            } else {
                                palette.text_primary
                            },
                        ));
                    });
            });
    }
}

impl eframe::App for BoughByteApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_scan();
        self.poll_updates();

        // Keep UI responsive during background tasks or active toast
        if self.active_scan.is_some()
            || matches!(
                self.update_status,
                UpdateStatus::Checking
                    | UpdateStatus::Downloading { .. }
                    | UpdateStatus::Installing
            )
            || self.toast.is_some()
        {
            ctx.request_repaint_after(Duration::from_millis(50));
        }

        let palette = if self.theme_applied != Some(self.settings.theme) {
            self.theme_applied = Some(self.settings.theme);
            apply_theme(ctx, self.settings.theme)
        } else {
            Palette::for_mode(self.settings.theme)
        };

        // Global keyboard shortcuts: Ctrl+F focuses filter, F5 refreshes scan
        let focus_filter = ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::F));
        let trigger_refresh = ctx.input(|i| i.key_pressed(egui::Key::F5));
        if trigger_refresh
            && self.active_scan.is_none()
            && let Some(target) = self.current_target.clone()
        {
            self.start_scan(target);
        }

        let progress_snap = self.active_scan.as_ref().map(|s| s.progress.snapshot());
        let is_scanning = self.active_scan.is_some();

        // Top Panel: Toolbar + Optional Auto-Update Banner
        let mut toolbar_action = ToolbarAction::None;
        let mut banner_action = UpdateBannerAction::None;

        egui::TopBottomPanel::top("top_chrome")
            .frame(Frame::NONE.fill(palette.bg_toolbar))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                toolbar_action = show_toolbar(
                    ui,
                    &palette,
                    &self.drives,
                    self.current_target.as_deref(),
                    &self.settings.recent_paths,
                    is_scanning,
                    progress_snap.as_ref(),
                    self.is_elevated,
                    self.settings.display_mode,
                    self.settings.unit,
                    self.tree_view.group_files,
                    self.tree.is_some(),
                    &mut self.filter_text,
                    focus_filter,
                    self.settings.theme,
                    &self.update_status,
                );

                banner_action = self.update_banner.show(ui, &self.update_status, &palette);
            });

        // Handle Toolbar actions
        match toolbar_action {
            ToolbarAction::None => {}
            ToolbarAction::StartScan(path) => self.start_scan(path),
            ToolbarAction::BrowseFolder => self.browse_and_scan(),
            ToolbarAction::RefreshScan => {
                if let Some(target) = self.current_target.clone() {
                    self.start_scan(target);
                }
            }
            ToolbarAction::StopScan => self.stop_scan(),
            ToolbarAction::RunAsAdmin => self.relaunch_as_admin(),
            ToolbarAction::SetDisplayMode(m) => {
                self.settings.display_mode = m;
                self.settings.save();
                self.tree_view.mark_dirty();
                self.treemap.invalidate();
            }
            ToolbarAction::SetSizeUnit(u) => {
                self.settings.unit = u;
                self.settings.save();
            }
            ToolbarAction::ExpandToLevel(lvl) => {
                if let Some(ref tree) = self.tree {
                    self.tree_view.expand_to_level(tree, lvl);
                }
            }
            ToolbarAction::ToggleGroupFiles => {
                self.tree_view.group_files = !self.tree_view.group_files;
                self.settings.group_files = self.tree_view.group_files;
                self.settings.save();
                self.tree_view.mark_dirty();
            }
            ToolbarAction::ExportCsv => self.export_tree(false),
            ToolbarAction::ExportJson => self.export_tree(true),
            ToolbarAction::ToggleTheme => {
                self.settings.theme = self.settings.theme.toggle();
                self.settings.save();
                self.theme_applied = None;
                self.treemap.invalidate();
            }
            ToolbarAction::CheckUpdates => self.start_update_check(true),
            ToolbarAction::ClearFilter => {
                self.filter_text.clear();
                self.tree_view.mark_dirty();
            }
        }

        // Handle Update Banner actions
        match banner_action {
            UpdateBannerAction::None => {}
            UpdateBannerAction::InstallUpdate(info) => self.start_update_install(info),
            UpdateBannerAction::RetryCheck => self.start_update_check(true),
            UpdateBannerAction::Dismiss => {
                if matches!(
                    self.update_status,
                    UpdateStatus::Error(_) | UpdateStatus::UpToDate { .. }
                ) {
                    self.update_status = UpdateStatus::Idle;
                }
            }
        }

        // Bottom Panel: 4-Segment Status Bar
        let mut status_action = StatusBarAction::None;
        egui::TopBottomPanel::bottom("status_bar")
            .frame(Frame::NONE.fill(palette.bg_toolbar))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                status_action = show_status_bar(
                    ui,
                    &palette,
                    self.tree.as_ref(),
                    is_scanning,
                    progress_snap.as_ref(),
                    self.is_elevated,
                );
            });
        if status_action == StatusBarAction::RunAsAdmin {
            self.relaunch_as_admin();
        }

        // Main Central Area: Empty Dashboard OR Resizable Split View
        let mut tree_action = TreeAction::None;
        let mut treemap_action = TreemapAction::None;
        let mut charts_action = ChartsAction::None;

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(palette.bg_panel))
            .show(ctx, |ui| {
                if self.tree.is_none() {
                    if is_scanning {
                        ui.centered_and_justified(|ui| {
                            ui.vertical_centered(|ui| {
                                ui.add_space(ui.available_height() * 0.35);
                                ui.spinner();
                                ui.add_space(10.0);
                                if let Some(ref target) = self.current_target {
                                    ui.label(
                                        RichText::new(format!("Scanning {}", target.display()))
                                            .strong()
                                            .size(15.0)
                                            .color(palette.text_primary),
                                    );
                                }
                                if let Some(ref snap) = progress_snap {
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new(format!(
                                            "{} files  •  {} folders  •  {}",
                                            boughbyte::model::format_count(snap.files_scanned),
                                            boughbyte::model::format_count(snap.dirs_scanned),
                                            format_bytes(snap.bytes_scanned, self.settings.unit),
                                        ))
                                        .monospace()
                                        .size(12.5)
                                        .color(palette.accent),
                                    );
                                }
                            });
                        });
                    } else {
                        self.render_empty_dashboard(ui, &palette);
                    }
                    return;
                }

                let avail_rect = ui.available_rect_before_wrap();
                let total_w = avail_rect.width().max(400.0);
                let splitter_w = 5.0;
                let left_w = ((total_w - splitter_w) * self.settings.split_fraction)
                    .clamp(340.0, (total_w - splitter_w - 280.0).max(340.0));
                let right_w = (total_w - splitter_w - left_w).max(200.0);

                let left_rect =
                    Rect::from_min_size(avail_rect.min, Vec2::new(left_w, avail_rect.height()));
                let split_rect = Rect::from_min_size(
                    Pos2::new(left_rect.right(), avail_rect.top()),
                    Vec2::new(splitter_w, avail_rect.height()),
                );
                let right_rect = Rect::from_min_size(
                    Pos2::new(split_rect.right(), avail_rect.top()),
                    Vec2::new(right_w, avail_rect.height()),
                );

                // Interactive Splitter Handle
                let split_resp =
                    ui.interact(split_rect, ui.id().with("main_vsplitter"), Sense::drag());
                if split_resp.hovered() || split_resp.dragged() {
                    ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
                if split_resp.dragged()
                    && let Some(pos) = ctx.pointer_latest_pos()
                {
                    let frac = ((pos.x - avail_rect.left()) / total_w).clamp(0.28, 0.78);
                    self.settings.split_fraction = frac;
                }
                if split_resp.drag_stopped() {
                    self.settings.save();
                }

                let split_col = if split_resp.dragged() {
                    palette.accent
                } else if split_resp.hovered() {
                    palette.border_strong
                } else {
                    palette.border_subtle
                };
                ui.painter()
                    .rect_filled(split_rect, CornerRadius::ZERO, palette.bg_canvas);
                ui.painter().line_segment(
                    [
                        Pos2::new(split_rect.center().x, split_rect.top()),
                        Pos2::new(split_rect.center().x, split_rect.bottom()),
                    ],
                    Stroke::new(1.0_f32, split_col),
                );

                // Left Pane: Directory Tree
                let mut left_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(left_rect)
                        .layout(Layout::top_down(Align::LEFT)),
                );
                left_ui.spacing_mut().item_spacing.y = 0.0;
                if let Some(ref tree) = self.tree {
                    tree_action = self.tree_view.show(
                        &mut left_ui,
                        tree,
                        &palette,
                        self.settings.display_mode,
                        self.settings.unit,
                        &self.filter_text,
                    );
                }

                // Right Pane: Tab Bar + Active View
                let mut right_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(right_rect)
                        .layout(Layout::top_down(Align::LEFT)),
                );
                right_ui.spacing_mut().item_spacing.y = 0.0;

                // Tab bar header
                Frame::NONE
                    .fill(palette.bg_header)
                    .inner_margin(Margin::symmetric(8, 0))
                    .show(&mut right_ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_height(26.0);
                        ui.horizontal_centered(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            for tab in RightTab::ALL {
                                let active = tab == self.right_tab;
                                let (t_rect, t_resp) = ui.allocate_exact_size(
                                    Vec2::new(
                                        match tab {
                                            RightTab::TopFiles => 96.0,
                                            RightTab::Extensions => 82.0,
                                            _ => 72.0,
                                        },
                                        26.0,
                                    ),
                                    Sense::click(),
                                );
                                if active {
                                    ui.painter().rect_filled(
                                        t_rect,
                                        CornerRadius::ZERO,
                                        palette.bg_panel,
                                    );
                                    ui.painter().rect_filled(
                                        Rect::from_min_max(
                                            Pos2::new(t_rect.left(), t_rect.bottom() - 2.0),
                                            t_rect.max,
                                        ),
                                        CornerRadius::ZERO,
                                        palette.accent,
                                    );
                                } else if t_resp.hovered() {
                                    ui.painter().rect_filled(
                                        t_rect,
                                        CornerRadius::ZERO,
                                        palette.bg_row_hover,
                                    );
                                }
                                ui.painter().text(
                                    t_rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    tab.label(),
                                    egui::FontId::proportional(12.0),
                                    if active {
                                        palette.accent
                                    } else {
                                        palette.text_secondary
                                    },
                                );
                                if t_resp.clicked() {
                                    self.right_tab = tab;
                                }
                            }
                        });
                    });

                let (tab_line, _) = right_ui.allocate_exact_size(
                    Vec2::new(right_ui.available_width(), 1.0),
                    Sense::hover(),
                );
                right_ui
                    .painter()
                    .rect_filled(tab_line, CornerRadius::ZERO, palette.border_subtle);

                if let Some(ref tree) = self.tree {
                    match self.right_tab {
                        RightTab::Treemap => {
                            treemap_action = self.treemap.show(
                                &mut right_ui,
                                tree,
                                self.tree_gen,
                                self.tree_view.selected,
                                &palette,
                                self.settings.display_mode,
                                self.settings.unit,
                            );
                        }
                        RightTab::Extensions => {
                            show_extensions_tab(
                                &mut right_ui,
                                &tree.analytics,
                                &palette,
                                self.settings.display_mode,
                                self.settings.unit,
                            );
                        }
                        RightTab::TopFiles => {
                            charts_action = show_top_files_tab(
                                &mut right_ui,
                                &tree.analytics,
                                &palette,
                                self.settings.unit,
                            );
                        }
                        RightTab::FileAges => {
                            show_file_ages_tab(
                                &mut right_ui,
                                &tree.analytics,
                                &palette,
                                self.settings.display_mode,
                                self.settings.unit,
                            );
                        }
                    }
                }
            });

        // Dispatch Tree / Treemap / Charts Actions
        match tree_action {
            TreeAction::None => {}
            TreeAction::Select(id) => {
                if let Some(ref tree) = self.tree
                    && let Some(node) = tree.get(id)
                {
                    if node.is_dir {
                        self.treemap.set_root(id);
                    } else if let Some(pid) = node.parent {
                        self.treemap.set_root(pid);
                    }
                }
            }
            TreeAction::DrillDownTreemap(id) => {
                self.treemap.set_root(id);
                self.right_tab = RightTab::Treemap;
            }
            TreeAction::OpenInExplorer(id) => self.open_node_in_explorer(id),
            TreeAction::CopyFullPath(id) => self.copy_node_path(ctx, id),
            TreeAction::ShowProperties(id) => self.show_node_properties(id),
            TreeAction::RescanFolder(id) => {
                if let Some(path) = self.tree.as_ref().map(|t| t.full_path(id)) {
                    self.start_scan(path);
                }
            }
            TreeAction::RequestRecycleBin(id) => self.request_recycle_node(id),
            TreeAction::SortChanged(col, dir) => {
                if let Some(ref mut tree) = self.tree {
                    tree.sort_children(col, dir);
                    self.tree_view.mark_dirty();
                }
            }
        }

        match treemap_action {
            TreemapAction::None => {}
            TreemapAction::Select(id) => {
                if let Some(ref tree) = self.tree {
                    self.tree_view.reveal_and_select(
                        tree,
                        id,
                        &self.filter_text,
                        self.settings.display_mode,
                    );
                }
            }
            TreemapAction::DrillDown(id) => {
                if let Some(ref tree) = self.tree {
                    self.tree_view.expanded.insert(id);
                    self.tree_view.reveal_and_select(
                        tree,
                        id,
                        &self.filter_text,
                        self.settings.display_mode,
                    );
                }
            }
            TreemapAction::OpenInExplorer(id) => self.open_node_in_explorer(id),
            TreemapAction::CopyFullPath(id) => self.copy_node_path(ctx, id),
            TreemapAction::ShowProperties(id) => self.show_node_properties(id),
            TreemapAction::RequestRecycleBin(id) => self.request_recycle_node(id),
        }

        match charts_action {
            ChartsAction::None => {}
            ChartsAction::RevealInTree(id) => {
                if let Some(ref tree) = self.tree {
                    self.tree_view.reveal_and_select(
                        tree,
                        id,
                        &self.filter_text,
                        self.settings.display_mode,
                    );
                }
            }
            ChartsAction::OpenInExplorer(id) => self.open_node_in_explorer(id),
            ChartsAction::CopyFullPath(id) => self.copy_node_path(ctx, id),
            ChartsAction::ShowProperties(id) => self.show_node_properties(id),
            ChartsAction::RequestRecycleBin(id) => self.request_recycle_node(id),
        }

        // Overlays: Recycle Confirmation Modal & Toast
        self.render_recycle_modal(ctx, &palette);
        self.render_toast(ctx, &palette);
    }
}

fn drive_card(ui: &mut Ui, drive: &DriveInfo, palette: &Palette) -> bool {
    let size = Vec2::new(244.0, 92.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let bg = if resp.hovered() {
        palette.bg_row_hover
    } else {
        palette.bg_elevated
    };
    let border = if resp.hovered() {
        palette.accent
    } else {
        palette.border_subtle
    };

    ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );

    let title = if drive.label.is_empty() {
        format!("Local Disk ({}:)", drive.letter)
    } else {
        format!("{} ({}:)", drive.label, drive.letter)
    };

    ui.painter().text(
        Pos2::new(rect.left() + 14.0, rect.top() + 20.0),
        egui::Align2::LEFT_CENTER,
        title,
        egui::FontId::proportional(13.5),
        palette.text_primary,
    );

    if !drive.fs_name.is_empty() {
        ui.painter().text(
            Pos2::new(rect.right() - 14.0, rect.top() + 20.0),
            egui::Align2::RIGHT_CENTER,
            &drive.fs_name,
            egui::FontId::monospace(11.0),
            palette.text_muted,
        );
    }

    let frac = drive.used_fraction();
    let bar_rect = Rect::from_min_max(
        Pos2::new(rect.left() + 14.0, rect.top() + 42.0),
        Pos2::new(rect.right() - 14.0, rect.top() + 50.0),
    );
    let bar_col = if frac > 0.9 {
        palette.danger
    } else if frac > 0.78 {
        palette.warning
    } else {
        palette.accent
    };
    draw_progress_bar(
        ui.painter(),
        bar_rect,
        frac,
        bar_col,
        palette.bar_track,
        4.0,
    );

    ui.painter().text(
        Pos2::new(rect.left() + 14.0, rect.bottom() - 18.0),
        egui::Align2::LEFT_CENTER,
        format!(
            "{} free of {}",
            format_bytes(drive.free_bytes, SizeUnit::Auto),
            format_bytes(drive.total_bytes, SizeUnit::Auto),
        ),
        egui::FontId::proportional(11.5),
        palette.text_secondary,
    );
    ui.painter().text(
        Pos2::new(rect.right() - 14.0, rect.bottom() - 18.0),
        egui::Align2::RIGHT_CENTER,
        format!("{:.0}%", frac * 100.0),
        egui::FontId::monospace(11.5),
        palette.accent,
    );

    resp.clicked()
}
