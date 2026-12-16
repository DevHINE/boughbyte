pub mod charts;
pub mod status_bar;
pub mod text;
pub mod theme;
pub mod toolbar;
pub mod tree_view;
pub mod treemap;
pub mod update_banner;

use crate::ui::charts::{
    ChartsAction, show_extensions_tab, show_file_ages_tab, show_top_files_tab,
};
use crate::ui::status_bar::{StatusBarAction, show_status_bar};
use crate::ui::text::{install_unicode_fallback_fonts, shape_for_display};
use crate::ui::theme::{
    Palette, ThemeMode, apply_theme, draw_animated_scan_bar, draw_close_icon, draw_progress_bar,
    draw_shield_icon_sized,
};
use crate::ui::toolbar::{ToolbarAction, ToolbarState, show_toolbar};
use crate::ui::tree_view::{
    TreeAction, TreeViewState, VisibleColumns, find_node_by_full_path, find_node_by_rel_path,
    rel_path_segments,
};
use crate::ui::treemap::{TreemapAction, TreemapView};
use crate::ui::update_banner::{UpdateBannerAction, UpdateBannerState};
use boughbyte::model::{
    DisplayMode, DriveInfo, NodeId, ScanProgress, ScanStats, ScanTree, SizeUnit, format_bytes,
};
use boughbyte::scanner;
use boughbyte::scanner::context_menu::{
    self, BoughByteMenuAction, NativeMenuResult, is_explorer_context_menu_registered,
    sync_explorer_context_menu,
};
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

const LOGO_64_RGBA: &[u8] = include_bytes!("../../assets/logo_64.rgba");

#[derive(Debug, Clone, PartialEq, Eq)]
enum ScanTarget {
    Path(PathBuf),
    AllDisks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RightTab {
    Treemap,
    Extensions,
    TopFiles,
    FileAges,
}

impl RightTab {
    pub const ALL: [RightTab; 4] = [
        RightTab::Treemap,
        RightTab::Extensions,
        RightTab::TopFiles,
        RightTab::FileAges,
    ];

    pub fn label(self) -> &'static str {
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
    pub always_run_as_admin: bool,
    pub admin_prompt_dismissed: bool,
    pub explorer_context_menu: bool,
    pub show_right_panel: bool,
    pub visible_columns: VisibleColumns,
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
            always_run_as_admin: false,
            admin_prompt_dismissed: false,
            explorer_context_menu: true,
            show_right_panel: true,
            visible_columns: VisibleColumns::default(),
        }
    }
}

impl AppSettings {
    pub fn settings_path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("BoughByte").join("settings.json"))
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

enum ScanEvent {
    Snapshot(ScanTree),
    Finished(Result<ScanTree, String>),
}

struct ActiveScan {
    progress: Arc<ScanProgress>,
    rx: Receiver<ScanEvent>,
    first_snapshot_applied: bool,
}

struct NativeMenuReply {
    node_id: NodeId,
    path: PathBuf,
    name: String,
    is_dir: bool,
    result: Result<NativeMenuResult, String>,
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

struct Toast {
    message: String,
    is_error: bool,
    expires_at: Instant,
}

#[derive(Debug, Default)]
struct AnimatedCounters {
    files: f64,
    dirs: f64,
    bytes: f64,
    animating: bool,
    settle_elapsed: f32,
}

impl AnimatedCounters {
    fn reset(&mut self) {
        self.files = 0.0;
        self.dirs = 0.0;
        self.bytes = 0.0;
        self.animating = false;
        self.settle_elapsed = 0.0;
    }

    fn is_animating(&self) -> bool {
        self.animating
    }

    fn step(
        &mut self,
        target_files: u64,
        target_dirs: u64,
        target_bytes: u64,
        dt: f32,
        is_scanning: bool,
    ) -> (u64, u64, u64) {
        if is_scanning {
            self.settle_elapsed = 0.0;
        } else {
            self.settle_elapsed = (self.settle_elapsed + dt).min(1.0);
        }

        if !is_scanning && self.settle_elapsed >= 0.28 {
            self.files = target_files as f64;
            self.dirs = target_dirs as f64;
            self.bytes = target_bytes as f64;
            self.animating = false;
            return (target_files, target_dirs, target_bytes);
        }

        let rate = if is_scanning { 18.0_f64 } else { 22.0_f64 };
        let alpha = 1.0 - (-rate * dt as f64).exp();

        let mut moving = false;
        moving |= smooth_counter(&mut self.files, target_files, alpha, false, is_scanning);
        moving |= smooth_counter(&mut self.dirs, target_dirs, alpha, false, is_scanning);
        moving |= smooth_counter(&mut self.bytes, target_bytes, alpha, true, is_scanning);
        self.animating = moving;

        (
            self.files.round().max(0.0) as u64,
            self.dirs.round().max(0.0) as u64,
            self.bytes.round().max(0.0) as u64,
        )
    }
}

fn smooth_counter(
    cur: &mut f64,
    target: u64,
    alpha: f64,
    is_bytes: bool,
    is_scanning: bool,
) -> bool {
    let t = target as f64;
    let snap_tol = if is_bytes && !is_scanning {
        (t * 0.0005).max(1.0)
    } else {
        1.0
    };
    if (t - *cur).abs() <= snap_tol {
        *cur = t;
        return false;
    }
    *cur += (t - *cur) * alpha;
    if (t - *cur).abs() <= snap_tol {
        *cur = t;
        false
    } else {
        true
    }
}

pub struct BoughByteApp {
    settings: AppSettings,
    drives: Vec<DriveInfo>,
    is_elevated: bool,
    logo_tex: Option<egui::TextureHandle>,

    current_target: Option<ScanTarget>,
    pending_select_path: Option<PathBuf>,
    tree: Option<ScanTree>,
    tree_gen: u64,
    active_scan: Option<ActiveScan>,
    animated_counters: AnimatedCounters,

    tree_view: TreeViewState,
    treemap: TreemapView,
    right_tab: RightTab,
    filter_text: String,

    context_menu_rx: Option<Receiver<NativeMenuReply>>,

    show_admin_modal: bool,
    admin_modal_remember: bool,

    update_status: UpdateStatus,
    update_banner: UpdateBannerState,
    update_rx: Option<Receiver<UpdateEvent>>,

    toast: Option<Toast>,
    theme_applied: Option<ThemeMode>,
}

impl BoughByteApp {
    pub fn new(ctx: &egui::Context, initial_path: Option<PathBuf>) -> Self {
        // Install Windows Unicode fallback fonts before first frame so Arabic/CJK/international
        // file & folder names render crisply with zero missing-glyph boxes.
        install_unicode_fallback_fonts(ctx);

        // Remove any leftover .old executable from a prior auto-update
        updater::cleanup_old_binary();

        let settings = AppSettings::load();
        let drives = scanner::list_drives();
        let is_elevated = scanner::is_elevated();

        // Auto-sync HKCU Windows Explorer context menu on startup when enabled so portable .exe
        // automatically registers "Scan with BoughByte" with its icon.
        if settings.explorer_context_menu && !is_explorer_context_menu_registered() {
            let _ = sync_explorer_context_menu(true);
        }

        let show_admin_modal =
            !is_elevated && !settings.always_run_as_admin && !settings.admin_prompt_dismissed;

        let mut tree_view = TreeViewState::default();
        tree_view.group_files = settings.group_files;

        let mut app = Self {
            settings,
            drives,
            is_elevated,
            logo_tex: None,
            current_target: None,
            pending_select_path: None,
            tree: None,
            tree_gen: 0,
            active_scan: None,
            animated_counters: AnimatedCounters::default(),
            tree_view,
            treemap: TreemapView::default(),
            right_tab: RightTab::Treemap,
            filter_text: String::new(),
            context_menu_rx: None,
            show_admin_modal,
            admin_modal_remember: false,
            update_status: UpdateStatus::Idle,
            update_banner: UpdateBannerState::default(),
            update_rx: None,
            toast: None,
            theme_applied: None,
        };

        if app.settings.auto_check_updates {
            app.start_update_check(false);
        }

        if let Some(path) = initial_path {
            app.start_scan_target(path);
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

    /// Starts scanning a CLI or user-picked target:
    /// - Folder or drive -> scans that exact folder/drive.
    /// - File -> scans its parent directory and automatically selects & highlights that exact file.
    fn start_scan_target(&mut self, path: PathBuf) {
        if path.is_file() {
            let parent = path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| path.clone());
            self.start_scan_internal(parent, Some(path));
        } else {
            self.start_scan_internal(path, None);
        }
    }

    fn start_scan(&mut self, path: PathBuf) {
        self.start_scan_internal(path, None);
    }

    fn start_scan_all_disks(&mut self) {
        if let Some(active) = self.active_scan.take() {
            active.progress.cancel();
        }

        self.drives = scanner::list_drives();
        if self.drives.is_empty() {
            self.show_toast("No accessible local drives found.", true);
            return;
        }

        let same_root = self.tree.as_ref().is_some_and(|t| t.is_virtual_root);
        self.current_target = Some(ScanTarget::AllDisks);
        self.pending_select_path = None;

        // Seed immediate live "This PC (All Disks)" virtual root listing all drives
        // so the UI populates instantly with zero waiting screen!
        if !same_root || self.tree.is_none() {
            let init_tree = ScanTree::new_virtual_root(&self.drives);
            let root_id = init_tree.root;
            self.tree_view.reset_for_tree(&init_tree);
            self.treemap.reset(root_id);
            self.tree = Some(init_tree);
            self.tree_gen = self.tree_gen.wrapping_add(1);
        }

        let progress = ScanProgress::new();
        let progress_thread = Arc::clone(&progress);
        let drives_thread = self.drives.clone();
        let (tx, rx) = mpsc::channel();
        let tx_snap = tx.clone();

        std::thread::spawn(move || {
            let res =
                scanner::scan_all_disks_streaming(&drives_thread, progress_thread, move |snap| {
                    let _ = tx_snap.send(ScanEvent::Snapshot(snap));
                });
            let _ = tx.send(ScanEvent::Finished(res));
        });

        self.animated_counters.reset();
        self.tree_view.wake_animations();
        self.active_scan = Some(ActiveScan {
            progress,
            rx,
            first_snapshot_applied: false,
        });
    }

    fn start_scan_internal(&mut self, scan_root: PathBuf, select_file: Option<PathBuf>) {
        if let Some(active) = self.active_scan.take() {
            active.progress.cancel();
        }

        let same_root = self.tree.as_ref().is_some_and(|t| {
            !t.is_virtual_root
                && t.root_path
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&scan_root.to_string_lossy())
        });

        self.current_target = Some(ScanTarget::Path(scan_root.clone()));
        self.pending_select_path = select_file;

        // Seed an immediate root tree if switching targets or starting fresh so the UI NEVER
        // blocks on a spinner overlay — folders & sizes populate live in front of the user!
        if !same_root || self.tree.is_none() {
            let init_tree = ScanTree::new(
                scan_root.clone(),
                ScanStats {
                    root_path: scan_root.clone(),
                    ..Default::default()
                },
            );
            let root_id = init_tree.root;
            self.tree_view.reset_for_tree(&init_tree);
            self.treemap.reset(root_id);
            self.tree = Some(init_tree);
            self.tree_gen = self.tree_gen.wrapping_add(1);
        }

        let progress = ScanProgress::new();
        let progress_thread = Arc::clone(&progress);
        let (tx, rx) = mpsc::channel();
        let tx_snap = tx.clone();

        std::thread::spawn(move || {
            let res = scanner::scan_path_streaming(&scan_root, progress_thread, move |snap| {
                let _ = tx_snap.send(ScanEvent::Snapshot(snap));
            });
            let _ = tx.send(ScanEvent::Finished(res));
        });

        self.animated_counters.reset();
        self.tree_view.wake_animations();
        self.active_scan = Some(ActiveScan {
            progress,
            rx,
            first_snapshot_applied: false,
        });
    }

    fn stop_scan(&mut self) {
        if let Some(ref active) = self.active_scan {
            active.progress.cancel();
        }
    }

    fn apply_incoming_tree(&mut self, mut tree: ScanTree, is_final: bool, is_first_snapshot: bool) {
        tree.sort_children(self.tree_view.sort_col, self.tree_view.sort_dir);

        // Preserve user's expanded folders, selection, and treemap focus across live snapshots
        // using relative paths so arena NodeId changes never collapse or jump the view.
        let prev_state = self
            .tree
            .as_ref()
            .filter(|prev| {
                (prev.is_virtual_root && tree.is_virtual_root)
                    || (!prev.is_virtual_root
                        && !tree.is_virtual_root
                        && prev
                            .root_path
                            .to_string_lossy()
                            .eq_ignore_ascii_case(&tree.root_path.to_string_lossy()))
            })
            .map(|prev| {
                let tree_state = self.tree_view.capture_path_state(prev);
                let treemap_path = self
                    .treemap
                    .root_id
                    .and_then(|id| rel_path_segments(prev, id));
                (tree_state, treemap_path)
            });

        if let Some((tree_state, treemap_path)) = prev_state {
            self.tree_view.restore_path_state(&tree, &tree_state);
            if is_first_snapshot {
                self.tree_view.expanded.insert(tree.root);
            }
            let next_tm_root = treemap_path
                .as_deref()
                .and_then(|segs| find_node_by_rel_path(&tree, segs))
                .filter(|&id| tree.get(id).is_some_and(|n| n.is_dir))
                .unwrap_or(tree.root);
            self.treemap.root_id = Some(next_tm_root);
            self.treemap.invalidate();
        } else {
            let root = tree.root;
            self.tree_view.reset_for_tree(&tree);
            self.treemap.reset(root);
        }

        // If launched on a single file (e.g. Explorer "Scan with BoughByte"), select & highlight it
        // as soon as it appears in the tree!
        if let Some(ref target_file) = self.pending_select_path.clone() {
            if let Some(nid) = tree
                .find_by_path(target_file)
                .or_else(|| find_node_by_full_path(&tree, target_file))
            {
                self.tree_view.reveal_and_select(
                    &tree,
                    nid,
                    &self.filter_text,
                    self.settings.display_mode,
                );
                if let Some(parent_id) = tree.get(nid).and_then(|n| n.parent) {
                    self.treemap.set_root(parent_id);
                }
                self.pending_select_path = None;
            } else if is_final {
                self.pending_select_path = None;
            }
        }

        let is_virtual = tree.is_virtual_root;
        let root_path = tree.root_path.clone();
        self.tree = Some(tree);
        self.tree_gen = self.tree_gen.wrapping_add(1);
        self.tree_view.mark_dirty();
        self.tree_view.wake_animations();

        if is_final {
            self.drives = scanner::list_drives();
            if !is_virtual {
                self.settings.push_recent(&root_path);
                self.settings.save();
            }
        }
    }

    fn poll_scan(&mut self) {
        let Some(ref mut active) = self.active_scan else {
            return;
        };

        let mut latest_snapshot: Option<ScanTree> = None;
        let mut finished: Option<Result<ScanTree, String>> = None;
        let mut disconnected = false;

        // Drain all queued snapshots to the newest one so the UI NEVER lags behind.
        loop {
            match active.rx.try_recv() {
                Ok(ScanEvent::Snapshot(snap)) => {
                    latest_snapshot = Some(snap);
                }
                Ok(ScanEvent::Finished(res)) => {
                    finished = Some(res);
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }

        let is_first = !active.first_snapshot_applied;

        if let Some(res) = finished {
            self.active_scan = None;
            match res {
                Ok(tree) => {
                    self.apply_incoming_tree(tree, true, is_first);
                }
                Err(err) => {
                    if !err.to_ascii_lowercase().contains("cancel") {
                        self.show_toast(format!("Scan failed: {err}"), true);
                    } else {
                        self.show_toast("Scan stopped.", false);
                    }
                }
            }
        } else if let Some(snap) = latest_snapshot {
            if let Some(ref mut act) = self.active_scan {
                act.first_snapshot_applied = true;
            }
            self.apply_incoming_tree(snap, false, is_first);
        } else if disconnected {
            self.active_scan = None;
        }
    }

    fn open_native_context_menu(&mut self, id: NodeId) {
        // Avoid overlapping two native Win32 popup menus at once.
        if self.context_menu_rx.is_some() {
            return;
        }
        let Some(ref tree) = self.tree else {
            return;
        };
        if tree.is_virtual_node(id) {
            return;
        }
        let Some(node) = tree.get(id) else {
            return;
        };
        self.tree_view.selected = Some(id);

        let path = tree.full_path(id);
        let is_dir = node.is_dir;
        let name = node.name.clone();

        let (tx, rx) = mpsc::channel();
        self.context_menu_rx = Some(rx);

        std::thread::spawn(move || {
            let result = context_menu::show_native_context_menu(&path, is_dir);
            let _ = tx.send(NativeMenuReply {
                node_id: id,
                path,
                name,
                is_dir,
                result,
            });
        });
    }

    fn poll_context_menu(&mut self, ctx: &egui::Context) {
        let Some(ref rx) = self.context_menu_rx else {
            return;
        };
        match rx.try_recv() {
            Ok(reply) => {
                self.context_menu_rx = None;
                self.handle_native_menu_reply(ctx, reply);
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.context_menu_rx = None;
            }
        }
    }

    fn handle_native_menu_reply(&mut self, ctx: &egui::Context, reply: NativeMenuReply) {
        match reply.result {
            Ok(NativeMenuResult::Cancelled) => {}
            Ok(NativeMenuResult::Custom(BoughByteMenuAction::RescanFolder)) => {
                let target = if reply.is_dir {
                    reply.path
                } else {
                    reply
                        .path
                        .parent()
                        .map(Path::to_path_buf)
                        .unwrap_or(reply.path)
                };
                self.start_scan(target);
            }
            Ok(NativeMenuResult::Custom(BoughByteMenuAction::FocusInTreemap)) => {
                if !self.settings.show_right_panel {
                    self.settings.show_right_panel = true;
                    self.settings.save();
                }
                self.right_tab = RightTab::Treemap;
                if let Some(ref tree) = self.tree {
                    let focus_id = if reply.is_dir {
                        reply.node_id
                    } else {
                        tree.get(reply.node_id)
                            .and_then(|n| n.parent)
                            .unwrap_or(tree.root)
                    };
                    self.treemap.set_root(focus_id);
                }
            }
            Ok(NativeMenuResult::Custom(BoughByteMenuAction::CopyFullPath)) => {
                let s = reply.path.to_string_lossy().to_string();
                ctx.copy_text(s.clone());
                self.show_toast(format!("Copied: {s}"), false);
            }
            Ok(NativeMenuResult::ShellCommandInvoked {
                path_exists_after: false,
            }) => {
                // Item was deleted or moved by the shell command — remove from tree immediately!
                if let Some(ref mut tree) = self.tree {
                    // Re-verify node still matches path in case a streaming update re-indexed nodes
                    let target_id = tree
                        .get(reply.node_id)
                        .filter(|_| tree.full_path(reply.node_id) == reply.path)
                        .map(|_| reply.node_id)
                        .or_else(|| find_node_by_full_path(tree, &reply.path));

                    if let Some(nid) = target_id {
                        let parent = tree.get(nid).and_then(|n| n.parent);
                        if tree.remove_node_from_tree(nid) {
                            tree.analytics = scanner::compute_analytics(tree);
                            self.tree_gen = self.tree_gen.wrapping_add(1);
                            if self.tree_view.selected == Some(nid) {
                                self.tree_view.selected = parent.or(Some(tree.root));
                            }
                            if self.treemap.root_id == Some(nid) {
                                self.treemap.set_root(parent.unwrap_or(tree.root));
                            }
                            self.tree_view.mark_dirty();
                            self.treemap.invalidate();
                            self.drives = scanner::list_drives();
                            self.show_toast(format!("Removed '{}'", reply.name), false);
                        }
                    }
                }
            }
            Ok(NativeMenuResult::ShellCommandInvoked {
                path_exists_after: true,
            }) => {}
            Err(err) => {
                self.show_toast(format!("Context menu error: {err}"), true);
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
                        Ok(()) => std::process::exit(0),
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
        if let Some(ScanTarget::Path(ref cur)) = self.current_target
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
        let current_path = match self.current_target {
            Some(ScanTarget::Path(ref p)) => Some(p.as_path()),
            _ => None,
        };
        let target = self.pending_select_path.as_deref().or(current_path);
        match scanner::relaunch_as_admin(target) {
            Ok(true) => std::process::exit(0),
            Ok(false) => self.show_toast("Administrator elevation cancelled.", false),
            Err(err) => self.show_toast(format!("Elevation failed: {err}"), true),
        }
    }

    fn open_node_in_explorer(&mut self, id: NodeId) {
        let Some(path) = self
            .tree
            .as_ref()
            .filter(|t| !t.is_virtual_node(id))
            .map(|t| t.full_path(id))
        else {
            return;
        };
        if let Err(err) = scanner::open_in_explorer(&path) {
            self.show_toast(format!("Could not open Explorer: {err}"), true);
        }
    }

    fn refresh_current_target(&mut self) {
        match self.current_target.clone() {
            Some(ScanTarget::Path(p)) => self.start_scan(p),
            Some(ScanTarget::AllDisks) => self.start_scan_all_disks(),
            None => {}
        }
    }

    fn render_empty_dashboard(
        &mut self,
        ui: &mut Ui,
        logo_tex: Option<&egui::TextureHandle>,
        palette: &Palette,
    ) {
        let mut scan_drive: Option<PathBuf> = None;
        let mut do_all_disks = false;
        let mut do_browse = false;

        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(34.0);
            ui.vertical_centered(|ui| {
                // Crisp 56x56 brand hero icon
                if let Some(tex) = logo_tex {
                    let (icon_rect, _) =
                        ui.allocate_exact_size(Vec2::new(56.0, 56.0), Sense::hover());
                    ui.painter().image(
                        tex.id(),
                        icon_rect,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    ui.add_space(10.0);
                }

                ui.label(
                    RichText::new("BoughByte Disk Space Analyzer")
                        .strong()
                        .size(22.0)
                        .color(palette.text_primary),
                );
                ui.add_space(5.0);
                let subtitle = if self.is_elevated {
                    "Administrator mode active — Direct NTFS MFT engine ready"
                } else {
                    "Select a drive, scan all disks simultaneously, or browse any folder"
                };
                ui.label(
                    RichText::new(subtitle)
                        .size(13.0)
                        .color(palette.text_secondary),
                );
                ui.add_space(22.0);

                // Drive cards grid
                let max_row_w = ui.available_width().min(790.0);
                ui.allocate_ui(Vec2::new(max_row_w, 0.0), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(14.0, 14.0);
                        for drive in &self.drives {
                            if drive_card(ui, drive, palette) {
                                scan_drive = Some(drive.path.clone());
                            }
                        }
                    });
                });

                ui.add_space(22.0);

                // Primary Actions Row: Scan All Disks (This PC) + Browse Folder...
                let row_w = if !self.drives.is_empty() {
                    388.0
                } else {
                    172.0
                };
                ui.allocate_ui(Vec2::new(row_w, 36.0), |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;

                        if !self.drives.is_empty() {
                            let all_btn = egui::Button::new(
                                RichText::new("Scan All Disks (This PC)")
                                    .strong()
                                    .size(13.0)
                                    .color(palette.accent_text),
                            )
                            .fill(palette.accent)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(7))
                            .min_size(Vec2::new(204.0, 36.0));
                            if ui
                                .add(all_btn)
                                .on_hover_text(
                                    "Scan every local drive simultaneously into a unified live view",
                                )
                                .clicked()
                            {
                                do_all_disks = true;
                            }
                        }

                        let browse_btn = egui::Button::new(
                            RichText::new("Browse Folder...")
                                .strong()
                                .size(13.0)
                                .color(if self.drives.is_empty() {
                                    palette.accent_text
                                } else {
                                    palette.text_primary
                                }),
                        )
                        .fill(if self.drives.is_empty() {
                            palette.accent
                        } else {
                            palette.bg_elevated
                        })
                        .stroke(if self.drives.is_empty() {
                            Stroke::NONE
                        } else {
                            Stroke::new(1.0_f32, palette.border_strong)
                        })
                        .corner_radius(CornerRadius::same(7))
                        .min_size(Vec2::new(168.0, 36.0));
                        if ui.add(browse_btn).clicked() {
                            do_browse = true;
                        }
                    });
                });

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
                        let shaped = shape_for_display(recent);
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(shaped.as_ref())
                                        .size(12.2)
                                        .color(palette.accent),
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

        if do_all_disks {
            self.start_scan_all_disks();
        } else if let Some(p) = scan_drive {
            self.start_scan(p);
        } else if do_browse {
            self.browse_and_scan();
        }
    }

    fn render_admin_startup_modal(&mut self, ctx: &egui::Context, palette: &Palette) {
        if !self.show_admin_modal {
            return;
        }

        // Subtle dimmed backdrop scrim
        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("admin_modal_scrim"))
            .fixed_pos(screen.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(screen.size(), Sense::click());
                let alpha = if palette.mode == ThemeMode::Dark {
                    155
                } else {
                    85
                };
                ui.painter().rect_filled(
                    rect,
                    CornerRadius::ZERO,
                    Color32::from_black_alpha(alpha),
                );
            });

        let mut do_elevate = false;
        let mut do_continue = false;

        egui::Area::new(egui::Id::new("admin_startup_modal"))
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(palette.bg_elevated)
                    .stroke(Stroke::new(1.0_f32, palette.border_strong))
                    .corner_radius(CornerRadius::same(12))
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 10],
                        blur: 28,
                        spread: 0,
                        color: Color32::from_black_alpha(if palette.mode == ThemeMode::Dark {
                            170
                        } else {
                            65
                        }),
                    })
                    .inner_margin(Margin::same(22))
                    .show(ui, |ui| {
                        ui.set_width(410.0);

                        // Header with Shield icon + Title
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            let (badge_rect, _) =
                                ui.allocate_exact_size(Vec2::new(38.0, 38.0), Sense::hover());
                            ui.painter().rect_filled(
                                badge_rect,
                                CornerRadius::same(9),
                                palette.accent_soft,
                            );
                            ui.painter().rect_stroke(
                                badge_rect,
                                CornerRadius::same(9),
                                Stroke::new(1.0_f32, palette.accent.gamma_multiply(0.45)),
                                StrokeKind::Inside,
                            );
                            draw_shield_icon_sized(
                                ui.painter(),
                                badge_rect.center(),
                                1.55,
                                palette.accent,
                            );

                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(
                                    RichText::new("Run as Administrator (Recommended)")
                                        .strong()
                                        .size(15.5)
                                        .color(palette.text_primary),
                                );
                                ui.label(
                                    RichText::new("Direct NTFS MFT Engine")
                                        .size(11.5)
                                        .color(palette.accent),
                                );
                            });
                        });

                        ui.add_space(12.0);

                        ui.label(
                            RichText::new(
                                "Enables direct NTFS MFT scanning for maximum speed and full access to protected folders.",
                            )
                            .size(13.0)
                            .color(palette.text_secondary),
                        );

                        ui.add_space(14.0);

                        // Remember choice box
                        Frame::NONE
                            .fill(palette.bg_panel)
                            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                            .corner_radius(CornerRadius::same(7))
                            .inner_margin(Margin::symmetric(12, 9))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.checkbox(
                                    &mut self.admin_modal_remember,
                                    RichText::new("Remember my choice")
                                        .size(12.5)
                                        .color(palette.text_primary),
                                );
                                ui.add_space(2.0);
                                ui.label(
                                    RichText::new(
                                        "Automatically start as Administrator next time, or don't ask again if you continue without Admin.",
                                    )
                                    .size(11.0)
                                    .color(palette.text_muted),
                                );
                            });

                        ui.add_space(18.0);

                        // Action buttons
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;

                            let primary_btn = egui::Button::new(
                                RichText::new("Restart as Administrator")
                                    .strong()
                                    .size(12.5)
                                    .color(palette.accent_text),
                            )
                            .fill(palette.accent)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(7))
                            .min_size(Vec2::new(172.0, 32.0));
                            if ui.add(primary_btn).clicked() {
                                do_elevate = true;
                            }

                            let secondary_btn = egui::Button::new(
                                RichText::new("Continue without Admin")
                                    .size(12.5)
                                    .color(palette.text_secondary),
                            )
                            .fill(palette.bg_panel)
                            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                            .corner_radius(CornerRadius::same(7))
                            .min_size(Vec2::new(158.0, 32.0));
                            if ui.add(secondary_btn).clicked()
                                || ui.input(|i| i.key_pressed(egui::Key::Escape))
                            {
                                do_continue = true;
                            }
                        });
                    });
            });

        if do_elevate {
            if self.admin_modal_remember {
                self.settings.always_run_as_admin = true;
                self.settings.admin_prompt_dismissed = true;
                self.settings.save();
            }
            self.show_admin_modal = false;
            self.relaunch_as_admin();
        } else if do_continue {
            if self.admin_modal_remember {
                self.settings.admin_prompt_dismissed = true;
                self.settings.save();
            }
            self.show_admin_modal = false;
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
            .anchor(egui::Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -36.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(palette.bg_elevated)
                    .stroke(Stroke::new(1.0_f32, border))
                    .corner_radius(CornerRadius::same(8))
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 4],
                        blur: 14,
                        spread: 0,
                        color: Color32::from_black_alpha(90),
                    })
                    .inner_margin(Margin::symmetric(14, 8))
                    .show(ui, |ui| {
                        let shaped_msg = shape_for_display(&toast.message);
                        ui.label(RichText::new(shaped_msg.as_ref()).size(12.2).color(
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
        self.poll_context_menu(ctx);
        self.poll_updates();

        let dt = ctx.input(|i| i.unstable_dt).clamp(0.001, 0.05);

        let palette = if self.theme_applied != Some(self.settings.theme) {
            self.theme_applied = Some(self.settings.theme);
            apply_theme(ctx, self.settings.theme)
        } else {
            Palette::for_mode(self.settings.theme)
        };

        // Upload embedded 64x64 RGBA brand logo once to GPU texture
        let logo_tex = self
            .logo_tex
            .get_or_insert_with(|| {
                let img = egui::ColorImage::from_rgba_unmultiplied([64, 64], LOGO_64_RGBA);
                ctx.load_texture("boughbyte_logo_64", img, egui::TextureOptions::LINEAR)
            })
            .clone();

        // Global keyboard shortcuts: Ctrl+F focuses filter, F5 refreshes scan
        let focus_filter = !self.show_admin_modal
            && ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::F));
        let trigger_refresh = !self.show_admin_modal && ctx.input(|i| i.key_pressed(egui::Key::F5));
        if trigger_refresh && self.active_scan.is_none() {
            self.refresh_current_target();
        }

        let is_scanning = self.active_scan.is_some();
        let progress_snap = self.active_scan.as_ref().map(|s| {
            let mut snap = s.progress.snapshot();
            let (files, dirs, bytes) = self.animated_counters.step(
                snap.files_scanned,
                snap.dirs_scanned,
                snap.bytes_scanned,
                dt,
                true,
            );
            snap.files_scanned = files;
            snap.dirs_scanned = dirs;
            snap.bytes_scanned = bytes;
            snap
        });
        if !is_scanning && self.animated_counters.is_animating() {
            if let Some(ref tree) = self.tree {
                let root = tree.root_node();
                self.animated_counters.step(
                    root.file_count,
                    root.folder_count,
                    root.allocated,
                    dt,
                    false,
                );
            } else {
                self.animated_counters.reset();
            }
        }

        // Top Panel: Sleek 2-Row Toolbar + Optional Auto-Update Banner
        let mut toolbar_action = ToolbarAction::None;
        let mut banner_action = UpdateBannerAction::None;

        let current_target_path = match self.current_target {
            Some(ScanTarget::Path(ref p)) => Some(p.as_path()),
            _ => None,
        };
        let is_all_disks = matches!(self.current_target, Some(ScanTarget::AllDisks));

        egui::TopBottomPanel::top("top_chrome")
            .frame(Frame::NONE.fill(palette.bg_toolbar))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let tb_state = ToolbarState {
                    logo_tex: Some(&logo_tex),
                    drives: &self.drives,
                    current_target: current_target_path,
                    is_all_disks,
                    recent_paths: &self.settings.recent_paths,
                    is_scanning,
                    progress: progress_snap.as_ref(),
                    is_elevated: self.is_elevated,
                    display_mode: self.settings.display_mode,
                    size_unit: self.settings.unit,
                    group_files: self.tree_view.group_files,
                    show_right_panel: self.settings.show_right_panel,
                    right_tab: self.right_tab,
                    visible_columns: self.settings.visible_columns,
                    explorer_context_menu: self.settings.explorer_context_menu,
                    always_run_as_admin: self.settings.always_run_as_admin,
                    has_tree: self.tree.is_some(),
                    focus_filter,
                    theme_mode: self.settings.theme,
                    update_status: &self.update_status,
                };
                toolbar_action = show_toolbar(ui, &palette, &tb_state, &mut self.filter_text);
                banner_action = self.update_banner.show(ui, &self.update_status, &palette);
            });

        // Handle Toolbar & View Menu actions
        match toolbar_action {
            ToolbarAction::None => {}
            ToolbarAction::StartScan(path) => self.start_scan(path),
            ToolbarAction::ScanAllDisks => self.start_scan_all_disks(),
            ToolbarAction::BrowseFolder => self.browse_and_scan(),
            ToolbarAction::RefreshScan => self.refresh_current_target(),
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
            ToolbarAction::SetShowRightPanel(show) => {
                self.settings.show_right_panel = show;
                self.settings.save();
            }
            ToolbarAction::SelectRightTab(tab) => {
                self.right_tab = tab;
                if !self.settings.show_right_panel {
                    self.settings.show_right_panel = true;
                    self.settings.save();
                }
            }
            ToolbarAction::SetVisibleColumns(cols) => {
                self.settings.visible_columns = cols;
                self.settings.save();
            }
            ToolbarAction::SetTheme(mode) => {
                if self.settings.theme != mode {
                    self.settings.theme = mode;
                    self.settings.save();
                    self.theme_applied = None;
                    self.treemap.invalidate();
                }
            }
            ToolbarAction::SetExplorerContextMenu(enabled) => {
                match sync_explorer_context_menu(enabled) {
                    Ok(()) => {
                        self.settings.explorer_context_menu = enabled;
                        self.settings.save();
                        if enabled {
                            self.show_toast(
                                "Added \"Scan with BoughByte\" to Windows Explorer menu.",
                                false,
                            );
                        } else {
                            self.show_toast(
                                "Removed \"Scan with BoughByte\" from Windows Explorer menu.",
                                false,
                            );
                        }
                    }
                    Err(err) => {
                        self.show_toast(
                            format!("Explorer context menu update failed: {err}"),
                            true,
                        );
                    }
                }
            }
            ToolbarAction::SetAlwaysRunAsAdmin(enabled) => {
                self.settings.always_run_as_admin = enabled;
                if enabled {
                    self.settings.admin_prompt_dismissed = true;
                }
                self.settings.save();
                if enabled {
                    self.show_toast("BoughByte will start as Administrator next launch.", false);
                } else {
                    self.show_toast("Disabled automatic Administrator startup.", false);
                }
            }
            ToolbarAction::ExportCsv => self.export_tree(false),
            ToolbarAction::ExportJson => self.export_tree(true),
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

        // Main Central Area: Empty Dashboard OR Full-Width Tree OR Resizable Split View
        let mut tree_action = TreeAction::None;
        let mut treemap_action = TreemapAction::None;
        let mut charts_action = ChartsAction::None;
        let mut hide_right_panel_clicked = false;

        let anim_time = ctx.input(|i| i.time);

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(palette.bg_panel))
            .show(ctx, |ui| {
                if self.tree.is_none() {
                    self.render_empty_dashboard(ui, Some(&logo_tex), &palette);
                    return;
                }

                let avail_rect = ui.available_rect_before_wrap();

                if !self.settings.show_right_panel {
                    // Full-width Directory Tree!
                    let mut left_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(avail_rect)
                            .layout(Layout::top_down(Align::LEFT)),
                    );
                    left_ui.spacing_mut().item_spacing.y = 0.0;
                    if is_scanning {
                        let (bar_rect, _) = left_ui.allocate_exact_size(
                            Vec2::new(left_ui.available_width(), 2.0),
                            Sense::hover(),
                        );
                        draw_animated_scan_bar(
                            left_ui.painter(),
                            bar_rect,
                            anim_time,
                            palette.accent,
                            palette.bar_track,
                        );
                    }
                    if let Some(ref tree) = self.tree {
                        tree_action = self.tree_view.show(
                            &mut left_ui,
                            tree,
                            &palette,
                            self.settings.display_mode,
                            self.settings.unit,
                            self.settings.visible_columns,
                            &self.filter_text,
                            dt,
                            is_scanning,
                        );
                    }
                    return;
                }

                // Resizable Split View (Left Directory Tree | Vertical Splitter | Right Analysis Panel)
                let total_w = avail_rect.width().max(400.0);
                let splitter_w = 5.0;
                let left_w = ((total_w - splitter_w) * self.settings.split_fraction)
                    .clamp(320.0, (total_w - splitter_w - 280.0).max(320.0));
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

                // Left Pane: Directory Tree (+ sleek 2px animated bar when streaming)
                let mut left_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(left_rect)
                        .layout(Layout::top_down(Align::LEFT)),
                );
                left_ui.spacing_mut().item_spacing.y = 0.0;
                if is_scanning {
                    let (bar_rect, _) = left_ui.allocate_exact_size(
                        Vec2::new(left_ui.available_width(), 2.0),
                        Sense::hover(),
                    );
                    draw_animated_scan_bar(
                        left_ui.painter(),
                        bar_rect,
                        anim_time,
                        palette.accent,
                        palette.bar_track,
                    );
                }
                if let Some(ref tree) = self.tree {
                    tree_action = self.tree_view.show(
                        &mut left_ui,
                        tree,
                        &palette,
                        self.settings.display_mode,
                        self.settings.unit,
                        self.settings.visible_columns,
                        &self.filter_text,
                        dt,
                        is_scanning,
                    );
                }

                // Right Pane: Tab Bar (with Close button) + Active View
                let mut right_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(right_rect)
                        .layout(Layout::top_down(Align::LEFT)),
                );
                right_ui.spacing_mut().item_spacing.y = 0.0;

                Frame::NONE
                    .fill(palette.bg_header)
                    .inner_margin(Margin::symmetric(8, 0))
                    .show(&mut right_ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_height(28.0);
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
                                        28.0,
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

                            // Far-right crisp Close (`×`) button to hide Analysis Panel
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let (close_rect, close_resp) =
                                    ui.allocate_exact_size(Vec2::new(22.0, 22.0), Sense::click());
                                if close_resp.hovered() {
                                    ui.painter().rect_filled(
                                        close_rect,
                                        CornerRadius::same(5),
                                        palette.bg_row_hover,
                                    );
                                }
                                draw_close_icon(
                                    ui.painter(),
                                    close_rect.center(),
                                    4.0,
                                    if close_resp.hovered() {
                                        palette.text_primary
                                    } else {
                                        palette.text_muted
                                    },
                                );
                                if close_resp
                                    .on_hover_text("Hide Analysis Panel (re-open from View menu)")
                                    .clicked()
                                {
                                    hide_right_panel_clicked = true;
                                }
                            });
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

        if hide_right_panel_clicked {
            self.settings.show_right_panel = false;
            self.settings.save();
        }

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
            TreeAction::ShowNativeContextMenu(id) => self.open_native_context_menu(id),
            TreeAction::RescanAllDisks => self.start_scan_all_disks(),
            TreeAction::ExpandAll => {
                if let Some(ref tree) = self.tree {
                    self.tree_view.expand_to_level(tree, usize::MAX);
                }
            }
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
            TreemapAction::ShowNativeContextMenu(id) => self.open_native_context_menu(id),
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
            ChartsAction::ShowNativeContextMenu(id) => self.open_native_context_menu(id),
        }

        // Overlays: Startup Admin Modal & Toast
        self.render_admin_startup_modal(ctx, &palette);
        self.render_toast(ctx, &palette);

        // Request full 60fps smooth frames while scanning OR while any counter/row animation
        // hasn't settled yet; once scanning finishes and animations settle (~0.25s), stop
        // requesting repaints so idle CPU stays at 0%!
        if self.active_scan.is_some()
            || self.animated_counters.is_animating()
            || self.tree_view.is_animating()
        {
            ctx.request_repaint();
        } else if self.context_menu_rx.is_some()
            || matches!(
                self.update_status,
                UpdateStatus::Checking
                    | UpdateStatus::Downloading { .. }
                    | UpdateStatus::Installing
            )
            || self.toast.is_some()
        {
            ctx.request_repaint_after(Duration::from_millis(60));
        }
    }
}

fn drive_card(ui: &mut Ui, drive: &DriveInfo, palette: &Palette) -> bool {
    let size = Vec2::new(248.0, 94.0);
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

    ui.painter().rect_filled(rect, CornerRadius::same(9), bg);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(9),
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );

    let title = if drive.label.is_empty() {
        format!("Local Disk ({}:)", drive.letter)
    } else {
        format!("{} ({}:)", shape_for_display(&drive.label), drive.letter)
    };

    ui.painter().text(
        Pos2::new(rect.left() + 14.0, rect.top() + 21.0),
        egui::Align2::LEFT_CENTER,
        title,
        egui::FontId::proportional(13.5),
        palette.text_primary,
    );

    if !drive.fs_name.is_empty() {
        ui.painter().text(
            Pos2::new(rect.right() - 14.0, rect.top() + 21.0),
            egui::Align2::RIGHT_CENTER,
            &drive.fs_name,
            egui::FontId::monospace(11.0),
            palette.text_muted,
        );
    }

    let frac = drive.used_fraction();
    let bar_rect = Rect::from_min_max(
        Pos2::new(rect.left() + 14.0, rect.top() + 43.0),
        Pos2::new(rect.right() - 14.0, rect.top() + 51.0),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_settings_defaults_and_legacy_upgrade() {
        let def = AppSettings::default();
        assert!(!def.always_run_as_admin);
        assert!(!def.admin_prompt_dismissed);
        assert!(def.explorer_context_menu);
        assert!(def.show_right_panel);
        assert_eq!(def.visible_columns, VisibleColumns::default());

        // Simulate loading a v0.1.0 settings.json lacking all v0.2.0 fields
        let legacy_json = r#"{"theme":"Light","group_files":false}"#;
        let upgraded: AppSettings = serde_json::from_str(legacy_json).expect("legacy json parses");
        assert_eq!(upgraded.theme, ThemeMode::Light);
        assert!(!upgraded.group_files);
        assert!(upgraded.explorer_context_menu);
        assert!(upgraded.show_right_panel);
        assert!(!upgraded.always_run_as_admin);
        assert!(upgraded.visible_columns.size);
        assert!(upgraded.visible_columns.modified);
    }

    #[test]
    fn settings_path_uses_boughbyte_appdata_folder() {
        let p = AppSettings::settings_path().expect("config_dir available");
        assert_eq!(
            p.file_name().and_then(|s| s.to_str()),
            Some("settings.json")
        );
        assert_eq!(
            p.parent()
                .and_then(|d| d.file_name())
                .and_then(|s| s.to_str()),
            Some("BoughByte")
        );
    }

    #[test]
    fn animated_counters_smoothly_climb_and_settle_after_scan() {
        let mut c = AnimatedCounters::default();
        c.reset();

        // First 60fps frame (16.6ms) while scanning climbs smoothly rather than jumping straight to target
        let (f1, d1, b1) = c.step(10_000, 500, 1_000_000_000, 1.0 / 60.0, true);
        assert!(f1 > 0 && f1 < 10_000, "f1={f1}");
        assert!(d1 > 0 && d1 < 500, "d1={d1}");
        assert!(b1 > 0 && b1 < 1_000_000_000, "b1={b1}");
        assert!(c.is_animating());

        // Subsequent frames climb monotonically
        let (f2, _, b2) = c.step(10_000, 500, 1_000_000_000, 1.0 / 60.0, true);
        assert!(f2 > f1 && f2 < 10_000);
        assert!(b2 > b1 && b2 < 1_000_000_000);

        // Once scanning finishes, settles to exact final targets within ~0.3s and stops animating
        let mut last = (0, 0, 0);
        for _ in 0..20 {
            last = c.step(10_000, 500, 1_000_000_000, 1.0 / 60.0, false);
        }
        assert_eq!(last, (10_000, 500, 1_000_000_000));
        assert!(!c.is_animating());
    }
}
