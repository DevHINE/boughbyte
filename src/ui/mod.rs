pub mod ai_advisor;
#[allow(dead_code)]
pub mod charts;
pub mod delete_panel;
pub mod feedback;
pub mod i18n;
pub mod status_bar;
pub mod text;
pub mod theme;
pub mod toolbar;
pub mod tree_view;
#[allow(dead_code)]
pub mod treemap;
pub mod update_banner;

use crate::ui::ai_advisor::{AiAdvisorAction, AiAdvisorState, AiSubTab};
use crate::ui::delete_panel::{
    ActiveDeleteState, show_delete_progress_card, show_delete_prompt_modal,
};
use crate::ui::feedback::{FeedbackAction, FeedbackContext, FeedbackModalState};
use crate::ui::i18n::{AppLanguage, TextKey, tr};
use crate::ui::status_bar::{CacheStatus, SessionDiff, StatusBarAction, show_status_bar};
use crate::ui::text::{
    build_unicode_font_definitions, install_fast_startup_fonts, shape_for_display,
};
use crate::ui::theme::{
    Palette, ThemeMode, apply_theme, draw_animated_scan_bar, draw_progress_bar,
    draw_shield_icon_sized,
};
use crate::ui::toolbar::{ToolbarAction, ToolbarState, show_toolbar};
use crate::ui::tree_view::{
    ColumnWidths, TreeAction, TreeViewState, VisibleColumns, compute_selection_summary,
    files_group_baseline_key, find_node_by_full_path, non_overlapping_selected_nodes,
};
use crate::ui::update_banner::{UpdateBannerAction, UpdateBannerState};
use boughbyte::ai::{
    self, AiSettings, AuditFinding, ChatMessage, ChatRole, PathPrivacyMap, SafetyLevel,
    SmartAuditReport,
};
use boughbyte::cache::{self, SyncOutcome};
use boughbyte::model::{
    DisplayMode, DriveInfo, NodeId, ScanProgress, ScanStats, ScanTree, SizeUnit, SortColumn,
    SortDir, format_bytes,
};
use boughbyte::scanner::context_menu::{
    self, BoughByteMenuAction, MultiMenuResult, NativeMenuResult,
    is_explorer_context_menu_registered, sync_explorer_context_menu,
};
use boughbyte::scanner::{self, DeleteEvent, DeleteRequestItem};
use boughbyte::updater::{self, CURRENT_VERSION, UpdateInfo, UpdateStatus};
use egui::{
    Align, Color32, CornerRadius, Frame, Layout, Margin, Pos2, Rect, RichText, Sense, Stroke,
    StrokeKind, Ui, Vec2,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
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

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RightTab {
    #[default]
    Treemap,
    Extensions,
    TopFiles,
    FileAges,
    AiAdvisor,
}

fn default_ui_zoom() -> f32 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub theme: ThemeMode,
    pub language: AppLanguage,
    pub unit: SizeUnit,
    pub display_mode: DisplayMode,
    pub auto_check_updates: bool,
    pub group_files: bool,
    pub split_fraction: f32,
    pub right_panel_width: Option<f32>,
    pub right_tab: RightTab,
    pub sort_column: SortColumn,
    pub sort_dir: SortDir,
    pub column_widths: ColumnWidths,
    pub window_size: Option<[f32; 2]>,
    #[serde(default = "default_ui_zoom")]
    pub ui_zoom: f32,
    pub enable_scan_cache: bool,
    pub last_scan_target: Option<String>,
    pub always_run_as_admin: bool,
    pub admin_prompt_dismissed: bool,
    pub explorer_context_menu: bool,
    pub show_right_panel: bool,
    pub visible_columns: VisibleColumns,
    pub onboarding_completed: bool,
    pub ai: AiSettings,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Dark,
            language: AppLanguage::En,
            unit: SizeUnit::Auto,
            display_mode: DisplayMode::Allocated,
            auto_check_updates: true,
            group_files: true,
            split_fraction: 0.56,
            right_panel_width: None,
            right_tab: RightTab::AiAdvisor,
            sort_column: SortColumn::Allocated,
            sort_dir: SortDir::Desc,
            column_widths: ColumnWidths::default(),
            window_size: None,
            ui_zoom: default_ui_zoom(),
            enable_scan_cache: true,
            last_scan_target: None,
            always_run_as_admin: false,
            admin_prompt_dismissed: false,
            explorer_context_menu: true,
            show_right_panel: true,
            visible_columns: VisibleColumns::default(),
            onboarding_completed: false,
            ai: AiSettings::default(),
        }
    }
}

impl AppSettings {
    pub const DEFAULT_WINDOW_SIZE: [f32; 2] = [1040.0, 680.0];
    pub const MIN_WINDOW_SIZE: [f32; 2] = [760.0, 480.0];
    pub const MAX_WINDOW_SIZE: [f32; 2] = [3840.0, 2160.0];
    pub const DEFAULT_RIGHT_PANEL_WIDTH: f32 = 360.0;
    pub const MIN_RIGHT_PANEL_WIDTH: f32 = 240.0;
    pub const MIN_UI_ZOOM: f32 = 0.80;
    pub const MAX_UI_ZOOM: f32 = 1.50;
    pub const UI_ZOOM_KEY_STEP: f32 = 0.05;
    pub const UI_ZOOM_WHEEL_STEP: f32 = 0.04;
    pub const UI_ZOOM_WHEEL_THRESHOLD: f32 = 120.0;
    pub const UI_ZOOM_MAX_WHEEL_STEPS_PER_FRAME: i32 = 2;

    pub fn settings_path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("BoughByte").join("settings.json"))
    }

    pub fn clamp_ui_zoom(zoom: f32) -> f32 {
        if !zoom.is_finite() {
            return default_ui_zoom();
        }
        ((zoom.clamp(Self::MIN_UI_ZOOM, Self::MAX_UI_ZOOM)) * 100.0).round() / 100.0
    }

    pub fn clamped_window_size(&self) -> [f32; 2] {
        match self.window_size {
            Some([w, h]) if w.is_finite() && h.is_finite() => [
                w.clamp(Self::MIN_WINDOW_SIZE[0], Self::MAX_WINDOW_SIZE[0]),
                h.clamp(Self::MIN_WINDOW_SIZE[1], Self::MAX_WINDOW_SIZE[1]),
            ],
            _ => Self::DEFAULT_WINDOW_SIZE,
        }
    }

    pub fn sanitized(mut self) -> Self {
        self.column_widths = self.column_widths.sanitized();
        self.ui_zoom = Self::clamp_ui_zoom(self.ui_zoom);
        if !self.split_fraction.is_finite() {
            self.split_fraction = 0.56;
        } else {
            self.split_fraction = self.split_fraction.clamp(0.28, 0.78);
        }
        self.right_panel_width = self
            .right_panel_width
            .filter(|w| w.is_finite())
            .map(|w| w.clamp(Self::MIN_RIGHT_PANEL_WIDTH, 2400.0));
        self.window_size = self
            .window_size
            .filter(|[w, h]| w.is_finite() && h.is_finite())
            .map(|[w, h]| {
                [
                    w.clamp(Self::MIN_WINDOW_SIZE[0], Self::MAX_WINDOW_SIZE[0]),
                    h.clamp(Self::MIN_WINDOW_SIZE[1], Self::MAX_WINDOW_SIZE[1]),
                ]
            });
        self.ai = self.ai.sanitized();
        self
    }

    pub fn load() -> Self {
        let Some(path) = Self::settings_path() else {
            return Self::default();
        };
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str::<Self>(&s).ok())
            .map(Self::sanitized)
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
}

/// Per-target session baseline captured on the first completed/cached tree for a target.
/// Persists across deletions and `Resync` on the same target so Before → After freed space
/// is calculated live until the user switches targets or resets the baseline.
#[derive(Debug, Clone)]
pub struct ScanBaseline {
    pub target_key: String,
    pub root_allocated: u64,
    #[allow(dead_code)]
    pub root_size: u64,
    pub root_files: u64,
    pub drive_free_bytes: u64,
    pub node_allocated: HashMap<String, u64>,
}

impl ScanBaseline {
    pub fn capture(target_key: String, tree: &ScanTree) -> Self {
        let root = tree.root_node();
        let mut node_allocated = HashMap::with_capacity(tree.nodes.len());
        let mut stack: Vec<(NodeId, String)> = Vec::with_capacity(256);
        stack.push((tree.root, String::new()));

        while let Some((id, key)) = stack.pop() {
            let Some(node) = tree.get(id) else {
                continue;
            };
            node_allocated.insert(key.clone(), node.allocated);
            if node.is_dir {
                let mut direct_files_alloc = 0u64;
                let mut direct_file_count = 0usize;
                for &cid in &node.children {
                    let Some(child) = tree.get(cid) else {
                        continue;
                    };
                    let child_lower = child.name.to_ascii_lowercase();
                    let child_key = if key.is_empty() {
                        child_lower
                    } else {
                        let mut k = String::with_capacity(key.len() + 1 + child_lower.len());
                        k.push_str(&key);
                        k.push('\\');
                        k.push_str(&child_lower);
                        k
                    };
                    if child.is_dir {
                        stack.push((cid, child_key));
                    } else {
                        direct_files_alloc = direct_files_alloc.saturating_add(child.allocated);
                        direct_file_count += 1;
                        node_allocated.insert(child_key, child.allocated);
                    }
                }
                if direct_file_count > 0 {
                    node_allocated.insert(files_group_baseline_key(&key), direct_files_alloc);
                }
            }
        }

        Self {
            target_key,
            root_allocated: root.allocated,
            root_size: root.size,
            root_files: root.file_count,
            drive_free_bytes: tree.stats.drive_free_bytes,
            node_allocated,
        }
    }

    pub fn diff(&self, tree: &ScanTree) -> SessionDiff {
        let root = tree.root_node();
        let after_allocated = root.allocated;
        let after_files = root.file_count;
        let delta_allocated = (after_allocated as i128 - self.root_allocated as i128)
            .clamp(i64::MIN as i128, i64::MAX as i128) as i64;
        let delta_files = (after_files as i128 - self.root_files as i128)
            .clamp(i64::MIN as i128, i64::MAX as i128) as i64;
        SessionDiff {
            before_allocated: self.root_allocated,
            after_allocated,
            delta_allocated,
            before_files: self.root_files,
            after_files,
            delta_files,
            before_free: self.drive_free_bytes,
            after_free: tree.stats.drive_free_bytes,
        }
    }
}

fn drop_tree_async(old: Option<Arc<ScanTree>>) {
    if let Some(tree) = old {
        if tree.nodes.len() > 2_000 {
            std::thread::spawn(move || drop(tree));
        } else {
            drop(tree);
        }
    }
}

fn drop_baseline_async(old: Option<ScanBaseline>) {
    if let Some(base) = old {
        if base.node_allocated.len() > 2_000 {
            std::thread::spawn(move || drop(base));
        } else {
            drop(base);
        }
    }
}

/// Lowers current background worker priority gently so start-screen auto-sync never lags the PC.
fn set_low_bg_thread_priority() {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

struct PresyncedEntry {
    tree: Arc<ScanTree>,
    outcome: Option<SyncOutcome>,
}

enum BgPresyncEvent {
    DriveStarted {
        drive_key: String,
    },
    DriveReady {
        drive_key: String,
        tree: Arc<ScanTree>,
        outcome: Option<SyncOutcome>,
    },
    AllDisksReady {
        tree: Arc<ScanTree>,
        outcome: Option<SyncOutcome>,
    },
    CacheBytesUpdated(u64),
    Finished,
}

struct ActiveBgPresync {
    progress: Arc<ScanProgress>,
    rx: Receiver<BgPresyncEvent>,
    active_drive_key: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DrivePresyncState {
    Idle,
    Syncing,
    Ready,
}

fn is_drive_root_path(p: &Path) -> bool {
    if p.parent().is_none() {
        return true;
    }
    let s = p.to_string_lossy();
    let bytes = s.as_bytes();
    bytes.len() <= 3
        && bytes.first().is_some_and(|b| b.is_ascii_alphabetic())
        && bytes.get(1) == Some(&b':')
        && (bytes.len() == 2 || bytes[2] == b'\\' || bytes[2] == b'/')
}

enum ScanEvent {
    CachedLoaded {
        generation: u64,
        tree: Arc<ScanTree>,
        sorted_by: (SortColumn, SortDir),
        has_checkpoints: bool,
    },
    Snapshot {
        generation: u64,
        tree: Arc<ScanTree>,
        sorted_by: (SortColumn, SortDir),
    },
    UsnSyncFinished {
        generation: u64,
        tree: Option<Arc<ScanTree>>,
        sorted_by: (SortColumn, SortDir),
        outcome: SyncOutcome,
    },
    FallbackToFullScan {
        generation: u64,
    },
    Finished {
        generation: u64,
        result: Result<Arc<ScanTree>, String>,
        sorted_by: (SortColumn, SortDir),
    },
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

enum ContextMenuReply {
    Single(NativeMenuReply),
    Multi {
        items: Vec<(NodeId, PathBuf, String)>,
        result: Result<MultiMenuResult, String>,
    },
}

type AiModelsResult = Result<Vec<(String, String)>, String>;

enum AiEvent {
    DeepAuditDone {
        tree_gen: u64,
        result: Result<ai::client::AiAuditResult, String>,
    },
    InspectDone {
        result: Result<ai::client::AiInspectResult, String>,
    },
    ChatDone {
        result: Result<ai::client::AiChatResult, String>,
    },
    ConnectionTested {
        result: Result<ai::client::ConnectionTestResult, String>,
    },
}

struct PendingDeleteModal {
    items: Vec<(NodeId, PathBuf, String, u64)>,
    total_allocated: u64,
}

struct StartupInitData {
    drives: Vec<DriveInfo>,
    cache_bytes: u64,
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
    max_files: u64,
    max_dirs: u64,
    max_bytes: u64,
    animating: bool,
    settle_elapsed: f32,
}

impl AnimatedCounters {
    fn reset(&mut self) {
        self.files = 0.0;
        self.dirs = 0.0;
        self.bytes = 0.0;
        self.max_files = 0;
        self.max_dirs = 0;
        self.max_bytes = 0;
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
        let dt = dt.clamp(0.001, 0.033);
        if is_scanning {
            self.settle_elapsed = 0.0;
            self.max_files = self.max_files.max(target_files);
            self.max_dirs = self.max_dirs.max(target_dirs);
            self.max_bytes = self.max_bytes.max(target_bytes);
        } else {
            self.settle_elapsed = (self.settle_elapsed + dt).min(1.0);
        }

        if !is_scanning && self.settle_elapsed >= 0.25 {
            self.files = target_files as f64;
            self.dirs = target_dirs as f64;
            self.bytes = target_bytes as f64;
            self.max_files = target_files;
            self.max_dirs = target_dirs;
            self.max_bytes = target_bytes;
            self.animating = false;
            return (target_files, target_dirs, target_bytes);
        }

        let (eff_files, eff_dirs, eff_bytes) = if is_scanning {
            (self.max_files, self.max_dirs, self.max_bytes)
        } else {
            (target_files, target_dirs, target_bytes)
        };

        let rate = if is_scanning { 7.5_f64 } else { 22.0_f64 };
        let alpha = 1.0 - (-rate * dt as f64).exp();

        let mut moving = false;
        moving |= smooth_counter(&mut self.files, eff_files, alpha, false, is_scanning);
        moving |= smooth_counter(&mut self.dirs, eff_dirs, alpha, false, is_scanning);
        moving |= smooth_counter(&mut self.bytes, eff_bytes, alpha, true, is_scanning);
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
    let raw_t = target as f64;
    let t = if is_scanning { raw_t.max(*cur) } else { raw_t };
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

/// Accumulates Ctrl+Wheel / trackpad zoom scroll units against a heavy threshold
/// (`AppSettings::UI_ZOOM_WHEEL_THRESHOLD`) so light touches never cause runaway zooming.
/// Resets immediately when `keep_accum` is false (e.g. `Ctrl` released) or when scroll
/// direction reverses. Returns discrete zoom steps clamped to `±UI_ZOOM_MAX_WHEEL_STEPS_PER_FRAME`.
pub(crate) fn accumulate_zoom_scroll(accum: &mut f32, delta_units: f32, keep_accum: bool) -> i32 {
    if !keep_accum || !accum.is_finite() {
        *accum = 0.0;
    }
    if !delta_units.is_finite() || delta_units.abs() < 1e-4 {
        return 0;
    }
    if *accum != 0.0 && accum.signum() != delta_units.signum() {
        *accum = 0.0;
    }
    *accum += delta_units;
    let threshold = AppSettings::UI_ZOOM_WHEEL_THRESHOLD;
    let raw_steps = (*accum / threshold).trunc() as i32;
    if raw_steps == 0 {
        return 0;
    }
    let clamped_steps = raw_steps.clamp(
        -AppSettings::UI_ZOOM_MAX_WHEEL_STEPS_PER_FRAME,
        AppSettings::UI_ZOOM_MAX_WHEEL_STEPS_PER_FRAME,
    );
    *accum -= raw_steps as f32 * threshold;
    *accum = accum.clamp(-threshold * 0.5, threshold * 0.5);
    clamped_steps
}

pub struct BoughByteApp {
    settings: AppSettings,
    drives: Vec<DriveInfo>,
    is_elevated: bool,
    logo_tex: Option<egui::TextureHandle>,

    current_target: Option<ScanTarget>,
    pending_select_path: Option<PathBuf>,
    pending_startup_path: Option<PathBuf>,
    tree: Option<Arc<ScanTree>>,
    tree_gen: u64,
    scan_generation: u64,
    baseline: Option<ScanBaseline>,
    baseline_user_mutated: bool,
    active_scan: Option<ActiveScan>,
    bg_presync: Option<ActiveBgPresync>,
    presynced_drives: HashMap<String, PresyncedEntry>,
    presynced_all_disks: Option<PresyncedEntry>,
    startup_init_rx: Option<Receiver<StartupInitData>>,
    fonts_rx: Option<Receiver<egui::FontDefinitions>>,
    local_audit_rx: Option<Receiver<(u64, SmartAuditReport)>>,
    baseline_rx: Option<Receiver<ScanBaseline>>,
    cache_bytes_rx: Option<Receiver<u64>>,
    sort_rx: Option<Receiver<(u64, ScanTree)>>,
    drives_refresh_rx: Option<Receiver<Vec<DriveInfo>>>,
    cache_status: CacheStatus,
    cached_cache_bytes: u64,
    animated_counters: AnimatedCounters,

    tree_view: TreeViewState,
    filter_text: String,

    ai_advisor: AiAdvisorState,
    ai_rx: Option<Receiver<AiEvent>>,
    ai_models_rx: Option<Receiver<AiModelsResult>>,

    context_menu_rx: Option<Receiver<ContextMenuReply>>,
    pending_delete: Option<PendingDeleteModal>,
    active_delete: Option<ActiveDeleteState>,

    show_welcome_modal: bool,
    show_admin_modal: bool,
    admin_modal_remember: bool,
    feedback_modal: FeedbackModalState,

    update_status: UpdateStatus,
    update_banner: UpdateBannerState,
    update_rx: Option<Receiver<UpdateEvent>>,

    toast: Option<Toast>,
    theme_applied: Option<ThemeMode>,
    pending_settings_save_at: Option<Instant>,
    last_observed_window_size: Option<[f32; 2]>,
    zoom_scroll_accum: f32,
    startup_started_at: Instant,
    is_closing: bool,
}

impl BoughByteApp {
    pub fn new(ctx: &egui::Context, initial_path: Option<PathBuf>) -> Self {
        let settings = AppSettings::load();

        // Load only the fast ~900 KB primary Unicode font synchronously (< 2ms) so the window
        // opens instantaneously; load the heavy ~45 MB CJK/symbol fallback fonts on a background thread.
        install_fast_startup_fonts(ctx, settings.language.code());
        let (fonts_tx, fonts_rx) = mpsc::channel();
        let ctx_fonts = ctx.clone();
        std::thread::spawn(move || {
            let full_fonts = build_unicode_font_definitions();
            let _ = fonts_tx.send(full_fonts);
            ctx_fonts.request_repaint();
        });

        // Sync native Win32 Shell context menu dark/light mode with BoughByte's theme.
        scanner::set_native_menu_dark_mode(settings.theme == ThemeMode::Dark);
        // Disable egui's built-in unpersisted zoom so BoughByte owns Ctrl+/Ctrl-/Ctrl+0/Ctrl+Wheel
        // and persists zoom_factor cleanly across launches.
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        ctx.set_zoom_factor(settings.ui_zoom);

        let is_elevated = scanner::is_elevated();

        // Move ALL startup disk/registry/cache I/O completely off the main thread so the window
        // renders its first frame immediately with zero hitching!
        let sync_ctx_menu = settings.explorer_context_menu;
        let (startup_tx, startup_rx) = mpsc::channel();
        let ctx_startup = ctx.clone();
        std::thread::spawn(move || {
            updater::cleanup_old_binary();
            if sync_ctx_menu && !is_explorer_context_menu_registered() {
                let _ = sync_explorer_context_menu(true);
            }
            let drives = scanner::list_drives();
            let cache_bytes = cache::cache_total_bytes();
            let _ = startup_tx.send(StartupInitData {
                drives,
                cache_bytes,
            });
            ctx_startup.request_repaint();
        });

        let show_welcome_modal = !settings.onboarding_completed;
        let show_admin_modal = !show_welcome_modal
            && !is_elevated
            && !settings.always_run_as_admin
            && !settings.admin_prompt_dismissed;

        let mut tree_view = TreeViewState::default();
        tree_view.group_files = settings.group_files;
        tree_view.sort_col = settings.sort_column;
        tree_view.sort_dir = settings.sort_dir;

        let initial_window_size = settings.window_size;

        Self {
            settings,
            drives: Vec::new(),
            is_elevated,
            logo_tex: None,
            current_target: None,
            pending_select_path: None,
            pending_startup_path: initial_path,
            tree: None,
            tree_gen: 0,
            scan_generation: 0,
            baseline: None,
            baseline_user_mutated: false,
            active_scan: None,
            bg_presync: None,
            presynced_drives: HashMap::new(),
            presynced_all_disks: None,
            startup_init_rx: Some(startup_rx),
            fonts_rx: Some(fonts_rx),
            local_audit_rx: None,
            baseline_rx: None,
            cache_bytes_rx: None,
            sort_rx: None,
            drives_refresh_rx: None,
            cache_status: CacheStatus::None,
            cached_cache_bytes: 0,
            animated_counters: AnimatedCounters::default(),
            tree_view,
            filter_text: String::new(),
            ai_advisor: AiAdvisorState::default(),
            ai_rx: None,
            ai_models_rx: None,
            context_menu_rx: None,
            pending_delete: None,
            active_delete: None,
            show_welcome_modal,
            show_admin_modal,
            admin_modal_remember: false,
            feedback_modal: FeedbackModalState::default(),
            update_status: UpdateStatus::Idle,
            update_banner: UpdateBannerState::default(),
            update_rx: None,
            toast: None,
            theme_applied: None,
            pending_settings_save_at: None,
            last_observed_window_size: initial_window_size,
            zoom_scroll_accum: 0.0,
            startup_started_at: Instant::now(),
            is_closing: false,
        }
    }

    fn show_toast(&mut self, message: impl Into<String>, is_error: bool) {
        self.toast = Some(Toast {
            message: message.into(),
            is_error,
            expires_at: Instant::now() + Duration::from_secs(4),
        });
    }

    fn mark_settings_dirty(&mut self) {
        self.pending_settings_save_at = Some(Instant::now() + Duration::from_millis(400));
    }

    fn save_settings_now(&mut self) {
        self.pending_settings_save_at = None;
        self.settings.save();
    }

    fn flush_debounced_settings(&mut self) {
        if self
            .pending_settings_save_at
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.save_settings_now();
        }
    }

    fn track_window_size(&mut self, ctx: &egui::Context) {
        let (viewport_size, is_minimized, is_maximized) = ctx.input(|i| {
            let vp = i.viewport();
            let sz = vp
                .inner_rect
                .map(|r| r.size())
                .unwrap_or_else(|| i.screen_rect().size());
            (
                sz,
                vp.minimized.unwrap_or(false),
                vp.maximized.unwrap_or(false),
            )
        });
        let zoom = ctx.zoom_factor().max(0.1);
        let os_logical = viewport_size * zoom;
        if is_minimized
            || is_maximized
            || !os_logical.x.is_finite()
            || !os_logical.y.is_finite()
            || os_logical.x < AppSettings::MIN_WINDOW_SIZE[0]
            || os_logical.y < AppSettings::MIN_WINDOW_SIZE[1]
        {
            return;
        }
        let next = [
            os_logical
                .x
                .clamp(
                    AppSettings::MIN_WINDOW_SIZE[0],
                    AppSettings::MAX_WINDOW_SIZE[0],
                )
                .round(),
            os_logical
                .y
                .clamp(
                    AppSettings::MIN_WINDOW_SIZE[1],
                    AppSettings::MAX_WINDOW_SIZE[1],
                )
                .round(),
        ];
        match self.last_observed_window_size {
            None => {
                // Record initial size without triggering a spurious save on startup.
                self.last_observed_window_size = Some(next);
            }
            Some(prev) if (prev[0] - next[0]).abs() >= 1.0 || (prev[1] - next[1]).abs() >= 1.0 => {
                self.last_observed_window_size = Some(next);
                self.settings.window_size = Some(next);
                self.mark_settings_dirty();
            }
            _ => {}
        }
    }

    fn set_ui_zoom(&mut self, ctx: &egui::Context, next: f32, force_toast: bool) {
        let clamped = AppSettings::clamp_ui_zoom(next);
        let changed = (clamped - self.settings.ui_zoom).abs() >= 0.005;
        if changed {
            self.settings.ui_zoom = clamped;
            ctx.set_zoom_factor(clamped);
            self.mark_settings_dirty();
        }
        if changed || force_toast {
            self.show_toast(format!("Zoom {:.0}%", clamped * 100.0), false);
        }
    }

    fn current_target_key(&self) -> Option<String> {
        match self.current_target {
            Some(ScanTarget::AllDisks) => Some(cache::ALL_DISKS_CACHE_KEY.to_string()),
            Some(ScanTarget::Path(ref p)) => Some(cache::cache_key_for_path(p)),
            None => None,
        }
    }

    fn current_session_diff(&self) -> Option<SessionDiff> {
        let tree = self.tree.as_ref()?;
        if tree.stats.is_partial {
            return None;
        }
        let target_key = self.current_target_key()?;
        let base = self.baseline.as_ref()?;
        if base.target_key != target_key {
            return None;
        }
        Some(base.diff(tree))
    }

    fn build_feedback_context(&self) -> FeedbackContext {
        let scan_engine = if self.cache_status.is_verified() {
            "Cached (USN)"
        } else if let Some(ref tree) = self.tree {
            tree.stats.engine.label()
        } else {
            "None"
        };
        let target_kind = match self.current_target {
            None => "None",
            Some(ScanTarget::AllDisks) => "All Disks",
            Some(ScanTarget::Path(ref p)) => {
                if is_drive_root_path(p) {
                    "Drive"
                } else {
                    "Folder"
                }
            }
        };
        let theme = match self.settings.theme {
            ThemeMode::Dark => "Dark",
            ThemeMode::Light => "Light",
        };
        let active_tab = if self.settings.show_right_panel {
            "AI Advisor"
        } else {
            "Tree"
        };
        let win = self
            .last_observed_window_size
            .unwrap_or_else(|| self.settings.clamped_window_size());
        FeedbackContext {
            version: CURRENT_VERSION,
            platform: "Windows x86_64",
            elevated: self.is_elevated,
            scan_engine,
            target_kind,
            theme,
            active_tab,
            right_panel_open: self.settings.show_right_panel,
            ui_zoom_pct: (self.settings.ui_zoom * 100.0).round().max(1.0) as u32,
            window_size: [
                win[0].round().max(0.0) as u32,
                win[1].round().max(0.0) as u32,
            ],
            cache_enabled: self.settings.enable_scan_cache,
            skipped_errors: self.tree.as_ref().map(|t| t.stats.error_count).unwrap_or(0),
        }
    }

    fn spawn_async_drives_refresh(&mut self) {
        let (tx, rx) = mpsc::channel();
        self.drives_refresh_rx = Some(rx);
        std::thread::spawn(move || {
            let drives = scanner::list_drives();
            let _ = tx.send(drives);
        });
    }

    fn poll_drives_refresh(&mut self) {
        let Some(ref rx) = self.drives_refresh_rx else {
            return;
        };
        match rx.try_recv() {
            Ok(drives) => {
                self.drives_refresh_rx = None;
                if !drives.is_empty() {
                    self.drives = drives;
                    self.sync_tree_drive_free_space();
                }
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.drives_refresh_rx = None;
            }
        }
    }

    fn poll_background_init(&mut self, ctx: &egui::Context) {
        if let Some(ref rx) = self.fonts_rx {
            match rx.try_recv() {
                Ok(full_fonts) => {
                    self.fonts_rx = None;
                    ctx.set_fonts(full_fonts);
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.fonts_rx = None;
                }
            }
        }

        if let Some(ref rx) = self.startup_init_rx {
            match rx.try_recv() {
                Ok(data) => {
                    self.startup_init_rx = None;
                    self.drives = data.drives;
                    self.cached_cache_bytes = data.cache_bytes;
                    if self.settings.auto_check_updates {
                        self.start_update_check(false);
                    }
                    if let Some(path) = self.pending_startup_path.take() {
                        self.start_scan_target(path);
                    } else if !self.drives.is_empty() && self.current_target.is_none() {
                        // Stay on the start screen so the user picks what to explore, while
                        // gently pre-syncing drives in the background for instant opening!
                        self.start_background_presync(ctx);
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.startup_init_rx = None;
                }
            }
        }

        if let Some(ref rx) = self.local_audit_rx {
            match rx.try_recv() {
                Ok((gen_id, report)) => {
                    self.local_audit_rx = None;
                    if gen_id == self.tree_gen {
                        self.ai_advisor.report = Some(report);
                        self.ai_advisor.report_tree_gen = gen_id;
                        self.ai_advisor.last_error = None;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.local_audit_rx = None;
                }
            }
        }

        if let Some(ref rx) = self.baseline_rx {
            match rx.try_recv() {
                Ok(next) => {
                    self.baseline_rx = None;
                    if self.current_target_key().as_deref() == Some(next.target_key.as_str()) {
                        let had_prev = self.baseline.is_some();
                        drop_baseline_async(self.baseline.replace(next));
                        if had_prev {
                            self.baseline_user_mutated = false;
                        }
                    } else {
                        drop_baseline_async(Some(next));
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.baseline_rx = None;
                }
            }
        }

        if let Some(ref rx) = self.cache_bytes_rx {
            match rx.try_recv() {
                Ok(bytes) => {
                    self.cache_bytes_rx = None;
                    self.cached_cache_bytes = bytes;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.cache_bytes_rx = None;
                }
            }
        }

        if let Some(ref rx) = self.sort_rx {
            match rx.try_recv() {
                Ok((gen_id, sorted_tree)) => {
                    self.sort_rx = None;
                    if gen_id == self.tree_gen {
                        let old = self.tree.replace(Arc::new(sorted_tree));
                        drop_tree_async(old);
                        self.tree_view.mark_dirty();
                    } else {
                        drop_tree_async(Some(Arc::new(sorted_tree)));
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.sort_rx = None;
                }
            }
        }
    }

    fn sync_tree_drive_free_space(&mut self) {
        let Some(ref mut tree_arc) = self.tree else {
            return;
        };
        let tree = Arc::make_mut(tree_arc);
        if tree.is_virtual_root {
            tree.stats.drive_total_bytes = self
                .drives
                .iter()
                .fold(0u64, |acc, d| acc.saturating_add(d.total_bytes));
            tree.stats.drive_free_bytes = self
                .drives
                .iter()
                .fold(0u64, |acc, d| acc.saturating_add(d.free_bytes));
        } else {
            let root_str = tree.root_path.to_string_lossy();
            if let Some(drive) = self.drives.iter().find(|d| {
                let dp = d.path.to_string_lossy();
                let prefix = dp.trim_end_matches(['\\', '/']);
                root_str.len() >= prefix.len()
                    && root_str
                        .get(..prefix.len())
                        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
            }) {
                tree.stats.drive_total_bytes = drive.total_bytes;
                tree.stats.drive_free_bytes = drive.free_bytes;
            }
        }
    }

    fn load_cached_tree_into_ui(
        &mut self,
        mut cached_tree: Arc<ScanTree>,
        sorted_by: (SortColumn, SortDir),
    ) {
        if sorted_by != (self.tree_view.sort_col, self.tree_view.sort_dir) {
            Arc::make_mut(&mut cached_tree)
                .sort_children(self.tree_view.sort_col, self.tree_view.sort_dir);
        }
        self.tree_view.reset_for_tree(&cached_tree);

        if let Some(ref target_file) = self.pending_select_path.clone()
            && let Some(nid) = cached_tree
                .find_by_path(target_file)
                .or_else(|| find_node_by_full_path(&cached_tree, target_file))
        {
            self.tree_view.reveal_and_select(
                &cached_tree,
                nid,
                &self.filter_text,
                self.settings.display_mode,
            );
            self.pending_select_path = None;
        }

        if cached_tree.stats.is_partial {
            Arc::make_mut(&mut cached_tree).stats.is_partial = false;
        }
        let old = self.tree.replace(cached_tree);
        drop_tree_async(old);
        self.tree_gen = self.tree_gen.wrapping_add(1);
        self.tree_view.mark_dirty();
    }

    fn spawn_async_baseline_if_needed(&mut self, allow_replace_unmutated: bool) {
        let Some(target_key) = self.current_target_key() else {
            return;
        };
        let has_matching = self
            .baseline
            .as_ref()
            .is_some_and(|b| b.target_key == target_key);
        if has_matching && (!allow_replace_unmutated || self.baseline_user_mutated) {
            return;
        }
        let Some(ref tree) = self.tree else {
            return;
        };
        if tree.stats.is_partial {
            return;
        }
        let tree_arc = Arc::clone(tree);
        let (tx, rx) = mpsc::channel();
        self.baseline_rx = Some(rx);
        std::thread::spawn(move || {
            let base = ScanBaseline::capture(target_key, &tree_arc);
            let _ = tx.send(base);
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
            self.start_scan_internal(parent, Some(path), false);
        } else {
            self.start_scan_internal(path, None, false);
        }
    }

    fn start_scan(&mut self, path: PathBuf) {
        self.start_scan_internal(path, None, false);
    }

    fn start_scan_all_disks(&mut self) {
        self.start_scan_all_disks_internal(false);
    }

    fn cancel_bg_presync(&mut self) {
        if let Some(bg) = self.bg_presync.take() {
            bg.progress.cancel();
        }
    }

    fn invalidate_presynced_cache(&mut self) {
        let old_drives = std::mem::take(&mut self.presynced_drives);
        let old_all = self.presynced_all_disks.take();
        if !old_drives.is_empty() || old_all.is_some() {
            std::thread::spawn(move || {
                drop(old_drives);
                drop(old_all);
            });
        }
    }

    fn start_background_presync(&mut self, ctx: &egui::Context) {
        if self.bg_presync.is_some()
            || self.active_scan.is_some()
            || self.tree.is_some()
            || self.drives.is_empty()
        {
            return;
        }

        let drives = self.drives.clone();
        let save_cache = self.settings.enable_scan_cache;
        let progress = ScanProgress::new();
        let progress_thread = Arc::clone(&progress);
        let (tx, rx) = mpsc::channel();
        let ctx_bg = ctx.clone();

        std::thread::spawn(move || {
            set_low_bg_thread_priority();
            let started = Instant::now();
            let mut ready_trees: Vec<Option<Arc<ScanTree>>> = vec![None; drives.len()];
            let mut all_disks_sent = false;

            // Phase 1: Instant cache + USN delta warm-up across every drive & All Disks (< 150ms)
            if save_cache {
                for (i, drive) in drives.iter().enumerate() {
                    if progress_thread.is_cancelled() {
                        return;
                    }
                    let key = cache::cache_key_for_path(&drive.path);
                    if let Some(cached) = cache::load_cached_scan_fast(&key)
                        && !cached.tree.is_virtual_root
                        && !cached.checkpoints.is_empty()
                    {
                        let cached_arc = Arc::new(cached.tree);
                        if let Some((patched_opt, new_cps, outcome)) =
                            cache::try_sync_arc_tree_usn(&cached_arc, &cached.checkpoints, false)
                        {
                            if progress_thread.is_cancelled() {
                                return;
                            }
                            let (final_arc, needs_save) = match patched_opt {
                                Some(patched) => (Arc::new(patched), true),
                                None => (cached_arc, false),
                            };
                            ready_trees[i] = Some(Arc::clone(&final_arc));
                            let _ = tx.send(BgPresyncEvent::DriveReady {
                                drive_key: key.clone(),
                                tree: Arc::clone(&final_arc),
                                outcome: Some(outcome),
                            });
                            ctx_bg.request_repaint();
                            if needs_save {
                                let _ = cache::save_cached_scan(&key, &final_arc, &new_cps);
                                let _ = tx.send(BgPresyncEvent::CacheBytesUpdated(
                                    cache::cache_total_bytes(),
                                ));
                            }
                        }
                    }
                }

                if !progress_thread.is_cancelled()
                    && let Some(cached) = cache::load_cached_scan_fast(cache::ALL_DISKS_CACHE_KEY)
                    && cached.tree.is_virtual_root
                    && !cached.checkpoints.is_empty()
                {
                    let cached_arc = Arc::new(cached.tree);
                    if let Some((patched_opt, new_cps, outcome)) =
                        cache::try_sync_arc_tree_usn(&cached_arc, &cached.checkpoints, true)
                    {
                        if progress_thread.is_cancelled() {
                            return;
                        }
                        let (final_arc, needs_save) = match patched_opt {
                            Some(patched) => (Arc::new(patched), true),
                            None => (cached_arc, false),
                        };
                        all_disks_sent = true;
                        let _ = tx.send(BgPresyncEvent::AllDisksReady {
                            tree: Arc::clone(&final_arc),
                            outcome: Some(outcome),
                        });
                        ctx_bg.request_repaint();
                        if needs_save {
                            let _ = cache::save_cached_scan(
                                cache::ALL_DISKS_CACHE_KEY,
                                &final_arc,
                                &new_cps,
                            );
                            let _ = tx.send(BgPresyncEvent::CacheBytesUpdated(
                                cache::cache_total_bytes(),
                            ));
                        }
                    }
                }
            }

            // Phase 2: Gentle one-by-one background sync for any drive without a fresh USN cache
            for (i, drive) in drives.iter().enumerate() {
                if ready_trees[i].is_some() {
                    continue;
                }
                if progress_thread.is_cancelled() {
                    return;
                }
                let key = cache::cache_key_for_path(&drive.path);
                let _ = tx.send(BgPresyncEvent::DriveStarted {
                    drive_key: key.clone(),
                });
                ctx_bg.request_repaint();

                let pre_cps: Vec<_> = if save_cache {
                    cache::query_drive_checkpoint(&drive.path)
                        .into_iter()
                        .collect()
                } else {
                    Vec::new()
                };

                if let Ok(tree) =
                    scanner::scan_path_for_ui(&drive.path, Arc::clone(&progress_thread), false, |_| {})
                {
                    if progress_thread.is_cancelled() {
                        return;
                    }
                    let arc = Arc::new(tree);
                    ready_trees[i] = Some(Arc::clone(&arc));
                    let _ = tx.send(BgPresyncEvent::DriveReady {
                        drive_key: key.clone(),
                        tree: Arc::clone(&arc),
                        outcome: None,
                    });
                    ctx_bg.request_repaint();
                    if save_cache {
                        let _ = cache::save_cached_scan(&key, &arc, &pre_cps);
                        let _ = tx.send(BgPresyncEvent::CacheBytesUpdated(
                            cache::cache_total_bytes(),
                        ));
                    }
                }
                std::thread::sleep(Duration::from_millis(60));
            }

            // Phase 3: Assemble unified All Disks tree instantly in memory if not already ready
            if !all_disks_sent
                && !progress_thread.is_cancelled()
                && ready_trees.iter().any(Option::is_some)
            {
                let refs: Vec<Option<&ScanTree>> =
                    ready_trees.iter().map(|opt| opt.as_deref()).collect();
                let merged = scanner::merge_drive_tree_refs_fast(
                    &drives,
                    &refs,
                    started.elapsed().as_millis() as u64,
                );
                let merged_arc = Arc::new(merged);
                let _ = tx.send(BgPresyncEvent::AllDisksReady {
                    tree: Arc::clone(&merged_arc),
                    outcome: None,
                });
                ctx_bg.request_repaint();
                if save_cache {
                    let cps = cache::query_all_drives_checkpoints(&drives);
                    let _ = cache::save_cached_scan(cache::ALL_DISKS_CACHE_KEY, &merged_arc, &cps);
                    let _ = tx.send(BgPresyncEvent::CacheBytesUpdated(
                        cache::cache_total_bytes(),
                    ));
                }
            }

            let _ = tx.send(BgPresyncEvent::Finished);
            ctx_bg.request_repaint();
        });

        self.bg_presync = Some(ActiveBgPresync {
            progress,
            rx,
            active_drive_key: None,
        });
    }

    fn poll_bg_presync(&mut self) {
        let mut finished = false;
        let mut ready_drives = Vec::new();
        let mut ready_all: Option<PresyncedEntry> = None;
        let mut next_cache_bytes: Option<u64> = None;

        if let Some(ref mut bg) = self.bg_presync {
            loop {
                match bg.rx.try_recv() {
                    Ok(BgPresyncEvent::DriveStarted { drive_key }) => {
                        bg.active_drive_key = Some(drive_key);
                    }
                    Ok(BgPresyncEvent::DriveReady {
                        drive_key,
                        tree,
                        outcome,
                    }) => {
                        if bg.active_drive_key.as_deref() == Some(drive_key.as_str()) {
                            bg.active_drive_key = None;
                        }
                        ready_drives.push((drive_key, PresyncedEntry { tree, outcome }));
                    }
                    Ok(BgPresyncEvent::AllDisksReady { tree, outcome }) => {
                        ready_all = Some(PresyncedEntry { tree, outcome });
                    }
                    Ok(BgPresyncEvent::CacheBytesUpdated(bytes)) => {
                        next_cache_bytes = Some(bytes);
                    }
                    Ok(BgPresyncEvent::Finished) => {
                        finished = true;
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        finished = true;
                        break;
                    }
                }
            }
        }

        for (key, entry) in ready_drives {
            self.presynced_drives.insert(key, entry);
        }
        if let Some(entry) = ready_all {
            self.presynced_all_disks = Some(entry);
        }
        if let Some(bytes) = next_cache_bytes {
            self.cached_cache_bytes = bytes;
        }
        if finished {
            self.bg_presync = None;
        }
    }

    fn start_scan_all_disks_internal(&mut self, force_full_scan: bool) {
        // Stop any background pre-sync immediately so foreground sync gets 100% priority.
        self.cancel_bg_presync();

        if !force_full_scan
            && let Some(entry) = self.presynced_all_disks.take()
        {
            self.scan_generation = self.scan_generation.wrapping_add(1);
            if let Some(active) = self.active_scan.take() {
                active.progress.cancel();
            }
            let cache_key = cache::ALL_DISKS_CACHE_KEY.to_string();
            if self
                .baseline
                .as_ref()
                .is_some_and(|b| b.target_key != cache_key)
            {
                drop_baseline_async(self.baseline.take());
                self.baseline_user_mutated = false;
            }
            self.current_target = Some(ScanTarget::AllDisks);
            self.pending_select_path = None;
            if self.settings.last_scan_target.as_deref() != Some(cache::ALL_DISKS_CACHE_KEY) {
                self.settings.last_scan_target = Some(cache::ALL_DISKS_CACHE_KEY.to_string());
                self.mark_settings_dirty();
            }
            self.cache_status = match entry.outcome {
                Some(SyncOutcome::InstantUpToDate { elapsed_ms }) => {
                    CacheStatus::UpToDateUsn { elapsed_ms }
                }
                Some(SyncOutcome::DeltaPatched {
                    changed_dirs,
                    elapsed_ms,
                }) => CacheStatus::SyncedUsn {
                    changed_dirs,
                    elapsed_ms,
                },
                _ => CacheStatus::None,
            };
            self.ai_advisor.reset_for_new_target();
            self.apply_incoming_tree(
                entry.tree,
                (SortColumn::Allocated, SortDir::Desc),
                true,
                true,
            );
            self.spawn_async_baseline_if_needed(false);
            self.ensure_local_audit_fresh();
            self.animated_counters.reset();
            return;
        }
        if force_full_scan {
            self.presynced_all_disks = None;
        }
        self.scan_generation = self.scan_generation.wrapping_add(1);
        let generation = self.scan_generation;

        if let Some(active) = self.active_scan.take() {
            active.progress.cancel();
        }

        // Avoid blocking the UI thread with synchronous Win32 drive enumeration when drives are
        // already cached; explicit Resync refreshes drives on the background worker thread.
        if self.drives.is_empty() {
            self.drives = scanner::list_drives();
            if self.drives.is_empty() {
                self.show_toast("No accessible local drives found.", true);
                return;
            }
        }

        let cache_key = cache::ALL_DISKS_CACHE_KEY.to_string();
        let same_root = self.tree.as_ref().is_some_and(|t| t.is_virtual_root);

        if self
            .baseline
            .as_ref()
            .is_some_and(|b| b.target_key != cache_key)
        {
            drop_baseline_async(self.baseline.take());
            self.baseline_user_mutated = false;
        }

        self.current_target = Some(ScanTarget::AllDisks);
        self.pending_select_path = None;
        if self.settings.last_scan_target.as_deref() != Some(cache::ALL_DISKS_CACHE_KEY) {
            self.settings.last_scan_target = Some(cache::ALL_DISKS_CACHE_KEY.to_string());
            self.mark_settings_dirty();
        }

        self.cache_status = CacheStatus::None;

        // Immediately (< 1ms on this exact frame!) drop the old tree off-thread and seed a live
        // virtual root listing all drives so switching NEVER freezes a single frame.
        if !same_root || self.tree.is_none() {
            drop_tree_async(self.tree.take());
            let init_tree = ScanTree::new_virtual_root(&self.drives);
            self.tree_view.reset_for_tree(&init_tree);
            self.ai_advisor.reset_for_new_target();
            self.tree = Some(Arc::new(init_tree));
            self.tree_gen = self.tree_gen.wrapping_add(1);
        }

        let save_cache = self.settings.enable_scan_cache;
        let has_complete_tree_on_screen =
            same_root && self.tree.as_ref().is_some_and(|t| !t.stats.is_partial);
        let sort_col = self.tree_view.sort_col;
        let sort_dir = self.tree_view.sort_dir;
        let sorted_by = (sort_col, sort_dir);
        let is_default_sort = sort_col == SortColumn::Allocated && sort_dir == SortDir::Desc;

        let progress = ScanProgress::new();
        let progress_thread = Arc::clone(&progress);
        let progress_snap = Arc::clone(&progress);
        let progress_check = Arc::clone(&progress);
        let cached_drives = self.drives.clone();
        let (tx, rx) = mpsc::channel();
        let tx_snap = tx.clone();
        let (cache_bytes_tx, cache_bytes_rx) = mpsc::channel();
        self.cache_bytes_rx = Some(cache_bytes_rx);

        std::thread::spawn(move || {
            let mut drives_thread = cached_drives;
            let mut suppress_partial_snapshots = has_complete_tree_on_screen;

            if !force_full_scan
                && save_cache
                && !progress_thread.is_cancelled()
                && let Some(mut cached) = cache::load_cached_scan_fast(&cache_key)
                && cached.tree.is_virtual_root
            {
                if progress_thread.is_cancelled() {
                    return;
                }
                if !is_default_sort {
                    cached.tree.sort_children(sort_col, sort_dir);
                }
                let has_checkpoints = !cached.checkpoints.is_empty();
                let cached_arc = Arc::new(cached.tree);

                if has_checkpoints {
                    let checkpoints = cached.checkpoints;
                    let _ = tx.send(ScanEvent::CachedLoaded {
                        generation,
                        tree: Arc::clone(&cached_arc),
                        sorted_by,
                        has_checkpoints: true,
                    });
                    suppress_partial_snapshots = true;
                    if progress_thread.is_cancelled() {
                        return;
                    }
                    // Zero-clone USN check across all drives in parallel!
                    if let Some((patched_opt, new_cps, outcome)) =
                        cache::try_sync_arc_tree_usn(&cached_arc, &checkpoints, true)
                    {
                        if progress_thread.is_cancelled() {
                            return;
                        }
                        let (tree_out, save_arc) = if let Some(mut delta_tree) = patched_opt {
                            if !is_default_sort {
                                delta_tree.sort_children(sort_col, sort_dir);
                            }
                            let arc = Arc::new(delta_tree);
                            (Some(Arc::clone(&arc)), Some(arc))
                        } else {
                            (None, None)
                        };
                        let _ = tx.send(ScanEvent::UsnSyncFinished {
                            generation,
                            tree: tree_out,
                            sorted_by,
                            outcome,
                        });
                        // Save updated cache strictly AFTER notifying UI so sync finishes instantly!
                        if let Some(arc_to_save) = save_arc {
                            let _ = cache::save_cached_scan(&cache_key, &arc_to_save, &new_cps);
                            let _ = cache_bytes_tx.send(cache::cache_total_bytes());
                        }
                        return;
                    }
                    let _ = tx.send(ScanEvent::FallbackToFullScan { generation });
                } else {
                    let _ = tx.send(ScanEvent::CachedLoaded {
                        generation,
                        tree: cached_arc,
                        sorted_by,
                        has_checkpoints: false,
                    });
                    suppress_partial_snapshots = true;
                }
            }

            if progress_thread.is_cancelled() {
                return;
            }
            if force_full_scan {
                let refreshed = scanner::list_drives();
                if !refreshed.is_empty() {
                    drives_thread = refreshed;
                }
            }

            let pre_cps = if save_cache {
                cache::query_all_drives_checkpoints(&drives_thread)
            } else {
                Vec::new()
            };
            let emit_snapshots = !suppress_partial_snapshots;
            let res = scanner::scan_all_disks_for_ui(
                &drives_thread,
                progress_thread,
                emit_snapshots,
                move |mut snap| {
                    if progress_snap.is_cancelled() {
                        return;
                    }
                    if !is_default_sort {
                        snap.sort_children(sort_col, sort_dir);
                    }
                    let _ = tx_snap.send(ScanEvent::Snapshot {
                        generation,
                        tree: Arc::new(snap),
                        sorted_by,
                    });
                },
            );
            if progress_check.is_cancelled() {
                return;
            }
            match res {
                Ok(mut final_tree) => {
                    if !is_default_sort {
                        final_tree.sort_children(sort_col, sort_dir);
                    }
                    let final_arc = Arc::new(final_tree);
                    let _ = tx.send(ScanEvent::Finished {
                        generation,
                        result: Ok(Arc::clone(&final_arc)),
                        sorted_by,
                    });
                    // Persist binary cache asynchronously AFTER UI already displays finished result!
                    if save_cache {
                        let _ = cache::save_cached_scan(&cache_key, &final_arc, &pre_cps);
                        let _ = cache_bytes_tx.send(cache::cache_total_bytes());
                    }
                }
                Err(err) => {
                    let _ = tx.send(ScanEvent::Finished {
                        generation,
                        result: Err(err),
                        sorted_by,
                    });
                }
            }
        });

        self.animated_counters.reset();
        self.tree_view.wake_animations();
        self.active_scan = Some(ActiveScan {
            progress,
            rx,
            first_snapshot_applied: false,
        });
    }

    fn start_scan_internal(
        &mut self,
        scan_root: PathBuf,
        select_file: Option<PathBuf>,
        force_full_scan: bool,
    ) {
        // Stop any background pre-sync immediately so the selected disk gets full speed!
        self.cancel_bg_presync();

        let cache_key = cache::cache_key_for_path(&scan_root);
        if !force_full_scan
            && let Some(entry) = self.presynced_drives.remove(&cache_key)
        {
            self.scan_generation = self.scan_generation.wrapping_add(1);
            if let Some(active) = self.active_scan.take() {
                active.progress.cancel();
            }
            if self
                .baseline
                .as_ref()
                .is_some_and(|b| b.target_key != cache_key)
            {
                drop_baseline_async(self.baseline.take());
                self.baseline_user_mutated = false;
            }
            self.current_target = Some(ScanTarget::Path(scan_root.clone()));
            self.pending_select_path = select_file;
            let target_str = scan_root.to_string_lossy().to_string();
            if self.settings.last_scan_target.as_deref() != Some(target_str.as_str()) {
                self.settings.last_scan_target = Some(target_str);
                self.mark_settings_dirty();
            }
            self.cache_status = match entry.outcome {
                Some(SyncOutcome::InstantUpToDate { elapsed_ms }) => {
                    CacheStatus::UpToDateUsn { elapsed_ms }
                }
                Some(SyncOutcome::DeltaPatched {
                    changed_dirs,
                    elapsed_ms,
                }) => CacheStatus::SyncedUsn {
                    changed_dirs,
                    elapsed_ms,
                },
                _ => CacheStatus::None,
            };
            self.ai_advisor.reset_for_new_target();
            self.apply_incoming_tree(
                entry.tree,
                (SortColumn::Allocated, SortDir::Desc),
                true,
                true,
            );
            self.spawn_async_baseline_if_needed(false);
            self.ensure_local_audit_fresh();
            self.animated_counters.reset();
            return;
        }
        if force_full_scan {
            self.presynced_drives.remove(&cache_key);
        }

        self.scan_generation = self.scan_generation.wrapping_add(1);
        let generation = self.scan_generation;

        if let Some(active) = self.active_scan.take() {
            active.progress.cancel();
        }
        let same_root = self.tree.as_ref().is_some_and(|t| {
            !t.is_virtual_root
                && t.root_path
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&scan_root.to_string_lossy())
        });

        if self
            .baseline
            .as_ref()
            .is_some_and(|b| b.target_key != cache_key)
        {
            drop_baseline_async(self.baseline.take());
            self.baseline_user_mutated = false;
        }

        self.current_target = Some(ScanTarget::Path(scan_root.clone()));
        self.pending_select_path = select_file;
        let target_str = scan_root.to_string_lossy().to_string();
        if self.settings.last_scan_target.as_deref() != Some(target_str.as_str()) {
            self.settings.last_scan_target = Some(target_str);
            self.mark_settings_dirty();
        }

        self.cache_status = CacheStatus::None;

        // Immediately (< 1ms on this exact frame!) move old tree off-thread to drop and seed an
        // instant root tree so switching drives NEVER freezes the UI!
        if !same_root || self.tree.is_none() {
            drop_tree_async(self.tree.take());
            let root_str = scan_root.to_string_lossy();
            let matching_drive = self.drives.iter().find(|d| {
                let dp = d.path.to_string_lossy();
                let prefix = dp.trim_end_matches(['\\', '/']);
                root_str.len() >= prefix.len()
                    && root_str
                        .get(..prefix.len())
                        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
            });
            let init_tree = ScanTree::new(
                scan_root.clone(),
                ScanStats {
                    root_path: scan_root.clone(),
                    is_partial: true,
                    drive_total_bytes: matching_drive.map(|d| d.total_bytes).unwrap_or(0),
                    drive_free_bytes: matching_drive.map(|d| d.free_bytes).unwrap_or(0),
                    fs_name: matching_drive
                        .map(|d| d.fs_name.clone())
                        .unwrap_or_default(),
                    cluster_size: matching_drive
                        .map(|d| d.cluster_size)
                        .filter(|&c| c > 0)
                        .unwrap_or(4096),
                    ..Default::default()
                },
            );
            self.tree_view.reset_for_tree(&init_tree);
            self.ai_advisor.reset_for_new_target();
            self.tree = Some(Arc::new(init_tree));
            self.tree_gen = self.tree_gen.wrapping_add(1);
        }

        let save_cache = self.settings.enable_scan_cache;
        let has_complete_tree_on_screen =
            same_root && self.tree.as_ref().is_some_and(|t| !t.stats.is_partial);
        let sort_col = self.tree_view.sort_col;
        let sort_dir = self.tree_view.sort_dir;
        let sorted_by = (sort_col, sort_dir);
        let is_default_sort = sort_col == SortColumn::Allocated && sort_dir == SortDir::Desc;

        let progress = ScanProgress::new();
        let progress_thread = Arc::clone(&progress);
        let progress_snap = Arc::clone(&progress);
        let progress_check = Arc::clone(&progress);
        let (tx, rx) = mpsc::channel();
        let tx_snap = tx.clone();
        let (cache_bytes_tx, cache_bytes_rx) = mpsc::channel();
        self.cache_bytes_rx = Some(cache_bytes_rx);

        std::thread::spawn(move || {
            let mut suppress_partial_snapshots = has_complete_tree_on_screen;

            if !force_full_scan
                && save_cache
                && !progress_thread.is_cancelled()
                && let Some(mut cached) = cache::load_cached_scan_fast(&cache_key)
                && !cached.tree.is_virtual_root
            {
                if progress_thread.is_cancelled() {
                    return;
                }
                if !is_default_sort {
                    cached.tree.sort_children(sort_col, sort_dir);
                }
                let has_checkpoints = !cached.checkpoints.is_empty();
                let cached_arc = Arc::new(cached.tree);

                if has_checkpoints {
                    let checkpoints = cached.checkpoints;
                    let _ = tx.send(ScanEvent::CachedLoaded {
                        generation,
                        tree: Arc::clone(&cached_arc),
                        sorted_by,
                        has_checkpoints: true,
                    });
                    suppress_partial_snapshots = true;
                    if progress_thread.is_cancelled() {
                        return;
                    }
                    // Zero-clone USN check!
                    if let Some((patched_opt, new_cps, outcome)) =
                        cache::try_sync_arc_tree_usn(&cached_arc, &checkpoints, false)
                    {
                        if progress_thread.is_cancelled() {
                            return;
                        }
                        let (tree_out, save_arc) = if let Some(mut delta_tree) = patched_opt {
                            if !is_default_sort {
                                delta_tree.sort_children(sort_col, sort_dir);
                            }
                            let arc = Arc::new(delta_tree);
                            (Some(Arc::clone(&arc)), Some(arc))
                        } else {
                            (None, None)
                        };
                        let _ = tx.send(ScanEvent::UsnSyncFinished {
                            generation,
                            tree: tree_out,
                            sorted_by,
                            outcome,
                        });
                        if let Some(arc_to_save) = save_arc {
                            let _ = cache::save_cached_scan(&cache_key, &arc_to_save, &new_cps);
                            let _ = cache_bytes_tx.send(cache::cache_total_bytes());
                        }
                        return;
                    }
                    let _ = tx.send(ScanEvent::FallbackToFullScan { generation });
                } else {
                    let _ = tx.send(ScanEvent::CachedLoaded {
                        generation,
                        tree: cached_arc,
                        sorted_by,
                        has_checkpoints: false,
                    });
                    suppress_partial_snapshots = true;
                }
            }

            if progress_thread.is_cancelled() {
                return;
            }

            let pre_cps: Vec<_> = if save_cache {
                cache::query_drive_checkpoint(&scan_root)
                    .into_iter()
                    .collect()
            } else {
                Vec::new()
            };
            let emit_snapshots = !suppress_partial_snapshots;
            let res = scanner::scan_path_for_ui(
                &scan_root,
                progress_thread,
                emit_snapshots,
                move |mut snap| {
                    if progress_snap.is_cancelled() {
                        return;
                    }
                    if !is_default_sort {
                        snap.sort_children(sort_col, sort_dir);
                    }
                    let _ = tx_snap.send(ScanEvent::Snapshot {
                        generation,
                        tree: Arc::new(snap),
                        sorted_by,
                    });
                },
            );
            if progress_check.is_cancelled() {
                return;
            }
            match res {
                Ok(mut final_tree) => {
                    if !is_default_sort {
                        final_tree.sort_children(sort_col, sort_dir);
                    }
                    let final_arc = Arc::new(final_tree);
                    let _ = tx.send(ScanEvent::Finished {
                        generation,
                        result: Ok(Arc::clone(&final_arc)),
                        sorted_by,
                    });
                    if save_cache {
                        let _ = cache::save_cached_scan(&cache_key, &final_arc, &pre_cps);
                        let _ = cache_bytes_tx.send(cache::cache_total_bytes());
                    }
                }
                Err(err) => {
                    let _ = tx.send(ScanEvent::Finished {
                        generation,
                        result: Err(err),
                        sorted_by,
                    });
                }
            }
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

    fn open_ai_advisor_tab(&mut self, sub_tab: AiSubTab) {
        self.settings.show_right_panel = true;
        self.ai_advisor.sub_tab = sub_tab;
        self.save_settings_now();
        if self.tree.is_none() {
            self.show_toast("Select a drive or folder to run AI Assistant.", false);
        } else {
            self.ensure_local_audit_fresh();
        }
    }

    fn ensure_local_audit_fresh(&mut self) {
        if self.active_scan.is_some() || self.local_audit_rx.is_some() {
            return;
        }
        let Some(ref tree) = self.tree else {
            return;
        };
        if tree.stats.is_partial {
            return;
        }
        if self.ai_advisor.report.is_none() || self.ai_advisor.report_tree_gen != self.tree_gen {
            self.run_local_audit_async();
        }
    }

    fn run_local_audit_async(&mut self) {
        let Some(ref tree) = self.tree else {
            return;
        };
        let tree_arc = Arc::clone(tree);
        let gen_id = self.tree_gen;
        let threshold = self.settings.ai.unused_days_threshold;
        let is_rtl = self.settings.language.is_rtl();
        let (tx, rx) = mpsc::channel();
        self.local_audit_rx = Some(rx);
        std::thread::spawn(move || {
            let report = ai::analyzer::run_local_audit(&tree_arc, threshold, is_rtl);
            let _ = tx.send((gen_id, report));
        });
    }

    fn start_ai_deep_audit(&mut self) {
        if self.ai_rx.is_some() {
            return;
        }
        let Some(ref tree) = self.tree else {
            return;
        };
        let is_rtl = self.settings.language.is_rtl();
        let target_lang = self.settings.language.to_ai_language();
        let existing_report = self.ai_advisor.report.clone();
        let settings = self.settings.ai.clone();
        let tree_arc = Arc::clone(tree);
        let tree_gen = self.tree_gen;

        self.ai_advisor.last_error = None;
        self.ai_advisor.busy_label = Some(format!(
            "Analyzing with {}...",
            settings.active_model_friendly_name()
        ));

        let (tx, rx) = mpsc::channel();
        self.ai_rx = Some(rx);
        std::thread::spawn(move || {
            let local_report = existing_report.unwrap_or_else(|| {
                ai::analyzer::run_local_audit(&tree_arc, settings.unused_days_threshold, is_rtl)
            });
            let privacy = PathPrivacyMap::new(settings.anonymize_username);
            let dossier = ai::analyzer::build_ai_disk_dossier(
                &tree_arc,
                &local_report,
                &privacy,
                settings.unused_days_threshold,
                settings.recommended_dossier_chars(),
            );
            let result = ai::client::run_ai_deep_audit(
                &settings,
                &dossier,
                &tree_arc,
                &privacy,
                target_lang,
            );
            let _ = tx.send(AiEvent::DeepAuditDone { tree_gen, result });
        });
    }

    fn start_ai_inspect_item(&mut self, node_id: NodeId) {
        if self.ai_rx.is_some() {
            return;
        }
        let Some(ref tree) = self.tree else {
            return;
        };
        let settings = self.settings.ai.clone();
        let is_rtl = self.settings.language.is_rtl();
        let target_lang = self.settings.language.to_ai_language();
        let Some(item_ctx) = ai::analyzer::build_item_inspect_context(
            tree,
            node_id,
            settings.unused_days_threshold,
            is_rtl,
        ) else {
            return;
        };
        let privacy = PathPrivacyMap::new(settings.anonymize_username);

        self.open_ai_advisor_tab(AiSubTab::Chat);
        let user_prompt = if is_rtl {
            format!("وش هذا العنصر: {} ؟ وهل حذفه آمن؟", item_ctx.path.display())
        } else {
            format!("What is {}? Is it safe to delete?", item_ctx.path.display())
        };
        self.ai_advisor.chat_messages.push(ChatMessage {
            role: ChatRole::User,
            content: user_prompt,
            model_label: None,
        });
        self.ai_advisor.last_error = None;
        self.ai_advisor.busy_label = Some(format!("Identifying '{}'...", item_ctx.name));

        let (tx, rx) = mpsc::channel();
        self.ai_rx = Some(rx);
        std::thread::spawn(move || {
            let result =
                ai::client::run_ai_inspect_item(&settings, &item_ctx, &privacy, target_lang);
            let _ = tx.send(AiEvent::InspectDone { result });
        });
    }

    fn start_ai_chat(&mut self, question: String) {
        if self.ai_rx.is_some() || question.trim().is_empty() {
            return;
        }
        let Some(ref tree) = self.tree else {
            return;
        };
        let is_rtl = self.settings.language.is_rtl();
        let ui_lang = self.settings.language.to_ai_language();
        let existing_report = self.ai_advisor.report.clone();
        let settings = self.settings.ai.clone();
        let tree_arc = Arc::clone(tree);
        let history = self.ai_advisor.chat_messages.clone();

        self.ai_advisor.chat_messages.push(ChatMessage {
            role: ChatRole::User,
            content: question.clone(),
            model_label: None,
        });
        self.ai_advisor.last_error = None;
        self.ai_advisor.busy_label = Some(format!(
            "Thinking with {}...",
            settings.provider.short_label()
        ));

        let (tx, rx) = mpsc::channel();
        self.ai_rx = Some(rx);
        std::thread::spawn(move || {
            let local_report = existing_report.unwrap_or_else(|| {
                ai::analyzer::run_local_audit(&tree_arc, settings.unused_days_threshold, is_rtl)
            });
            let privacy = PathPrivacyMap::new(settings.anonymize_username);
            let dossier = ai::analyzer::build_ai_disk_dossier(
                &tree_arc,
                &local_report,
                &privacy,
                settings.unused_days_threshold,
                settings.recommended_dossier_chars(),
            );
            let result = ai::client::run_ai_chat(
                &settings,
                &dossier,
                &history,
                &question,
                &privacy,
                ui_lang,
            );
            let _ = tx.send(AiEvent::ChatDone { result });
        });
    }

    fn start_fetch_ai_models(&mut self) {
        if self.ai_models_rx.is_some() {
            return;
        }
        let settings = self.settings.ai.clone();
        self.ai_advisor.fetching_models = true;
        self.ai_advisor.last_error = None;
        let (tx, rx) = mpsc::channel();
        self.ai_models_rx = Some(rx);
        std::thread::spawn(move || {
            let res = ai::client::fetch_provider_models(&settings);
            let _ = tx.send(res);
        });
    }

    fn start_test_ai_connection(&mut self) {
        if self.ai_rx.is_some() {
            return;
        }
        let settings = self.settings.ai.clone();
        self.ai_advisor.test_status = None;
        self.ai_advisor.last_error = None;
        self.ai_advisor.busy_label = Some(format!(
            "Testing {} ({})...",
            settings.provider.short_label(),
            settings.active_model()
        ));
        let (tx, rx) = mpsc::channel();
        self.ai_rx = Some(rx);
        std::thread::spawn(move || {
            let result = ai::client::test_provider_connection(&settings);
            let _ = tx.send(AiEvent::ConnectionTested { result });
        });
    }

    fn poll_ai(&mut self) {
        if let Some(ref rx) = self.ai_models_rx
            && let Ok(res) = rx.try_recv()
        {
            self.ai_models_rx = None;
            self.ai_advisor.fetching_models = false;
            match res {
                Ok(models) => {
                    let count = models.len();
                    self.ai_advisor.live_models = models;
                    self.show_toast(format!("Loaded {count} live models."), false);
                }
                Err(err) => {
                    self.ai_advisor.last_error = Some(err);
                }
            }
        }

        let Some(ref rx) = self.ai_rx else {
            return;
        };
        let evt = match rx.try_recv() {
            Ok(e) => e,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.ai_rx = None;
                self.ai_advisor.busy_label = None;
                return;
            }
        };
        self.ai_rx = None;
        self.ai_advisor.busy_label = None;

        match evt {
            AiEvent::DeepAuditDone { tree_gen, result } => match result {
                Ok(ai_res) => {
                    let mut report = self.ai_advisor.report.take().unwrap_or_default();
                    let ai_count = ai_res.findings.len();
                    merge_ai_findings_into_report(&mut report.findings, ai_res.findings);
                    report.ai_summary = Some(ai_res.summary);
                    report.ai_model_used = Some(ai_res.model_used.clone());
                    self.ai_advisor.report = Some(report);
                    self.ai_advisor.report_tree_gen = tree_gen;
                    self.show_toast(
                        format!(
                            "AI Deep Audit finished ({ai_count} insights via {})",
                            ai_res.model_used
                        ),
                        false,
                    );
                }
                Err(err) => {
                    self.ai_advisor.last_error = Some(err);
                }
            },
            AiEvent::InspectDone { result } => match result {
                Ok(res) => {
                    self.ai_advisor.chat_messages.push(ChatMessage {
                        role: ChatRole::Assistant,
                        content: res.answer,
                        model_label: Some(res.model_used),
                    });
                }
                Err(err) => {
                    self.ai_advisor.last_error = Some(err);
                }
            },
            AiEvent::ChatDone { result } => match result {
                Ok(res) => {
                    self.ai_advisor.chat_messages.push(ChatMessage {
                        role: ChatRole::Assistant,
                        content: res.reply,
                        model_label: Some(res.model_used),
                    });
                }
                Err(err) => {
                    self.ai_advisor.last_error = Some(err);
                }
            },
            AiEvent::ConnectionTested { result } => match result {
                Ok(ok) => {
                    let msg = format!("Connected ({} ms) • {}", ok.latency_ms, ok.model_used);
                    self.ai_advisor.test_status = Some((true, msg.clone()));
                    self.show_toast(msg, false);
                }
                Err(err) => {
                    self.ai_advisor.test_status = Some((false, "Connection failed".to_string()));
                    self.ai_advisor.last_error = Some(err);
                }
            },
        }
    }

    fn apply_incoming_tree(
        &mut self,
        mut tree: Arc<ScanTree>,
        sorted_by: (SortColumn, SortDir),
        is_final: bool,
        is_first_snapshot: bool,
    ) {
        if sorted_by != (self.tree_view.sort_col, self.tree_view.sort_dir) {
            Arc::make_mut(&mut tree)
                .sort_children(self.tree_view.sort_col, self.tree_view.sort_dir);
        }

        // Preserve user's expanded folders and selection across live snapshots using relative paths.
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
            .map(|prev| self.tree_view.capture_path_state(prev));

        if let Some(tree_state) = prev_state {
            self.tree_view.restore_path_state(&tree, &tree_state);
            if is_first_snapshot {
                self.tree_view.expanded.insert(tree.root);
            }
        } else {
            self.tree_view.reset_for_tree(&tree);
        }

        // If launched on a single file (e.g. Explorer "Scan with BoughByte"), select & highlight it.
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
                self.pending_select_path = None;
            } else if is_final {
                self.pending_select_path = None;
            }
        }

        let old = self.tree.replace(tree);
        drop_tree_async(old);
        self.tree_gen = self.tree_gen.wrapping_add(1);
        self.tree_view.mark_dirty();
        self.tree_view.wake_animations();

        if is_final {
            self.save_settings_now();
        }
    }

    fn poll_scan(&mut self) {
        struct PendingCached {
            tree: Arc<ScanTree>,
            sorted_by: (SortColumn, SortDir),
            has_checkpoints: bool,
        }
        struct PendingUsn {
            tree: Option<Arc<ScanTree>>,
            sorted_by: (SortColumn, SortDir),
            outcome: SyncOutcome,
        }
        struct PendingFinished {
            result: Result<Arc<ScanTree>, String>,
            sorted_by: (SortColumn, SortDir),
        }

        let Some(ref mut active) = self.active_scan else {
            return;
        };
        let current_gen = self.scan_generation;

        let mut cached_loaded: Option<PendingCached> = None;
        let mut latest_snapshot: Option<(Arc<ScanTree>, (SortColumn, SortDir))> = None;
        let mut usn_finished: Option<PendingUsn> = None;
        let mut fallback_to_full = false;
        let mut finished: Option<PendingFinished> = None;
        let mut disconnected = false;

        // Drain all queued events to the newest one, ignoring any stale generation events.
        loop {
            match active.rx.try_recv() {
                Ok(ScanEvent::CachedLoaded {
                    generation,
                    tree,
                    sorted_by,
                    has_checkpoints,
                }) => {
                    if generation == current_gen {
                        if let Some(old) = cached_loaded.replace(PendingCached {
                            tree,
                            sorted_by,
                            has_checkpoints,
                        }) {
                            drop_tree_async(Some(old.tree));
                        }
                    } else {
                        drop_tree_async(Some(tree));
                    }
                }
                Ok(ScanEvent::Snapshot {
                    generation,
                    tree,
                    sorted_by,
                }) => {
                    if generation == current_gen {
                        if let Some((old_snap, _)) = latest_snapshot.replace((tree, sorted_by)) {
                            drop_tree_async(Some(old_snap));
                        }
                    } else {
                        drop_tree_async(Some(tree));
                    }
                }
                Ok(ScanEvent::UsnSyncFinished {
                    generation,
                    tree,
                    sorted_by,
                    outcome,
                }) => {
                    if generation == current_gen {
                        usn_finished = Some(PendingUsn {
                            tree,
                            sorted_by,
                            outcome,
                        });
                        break;
                    } else {
                        drop_tree_async(tree);
                    }
                }
                Ok(ScanEvent::FallbackToFullScan { generation }) => {
                    if generation == current_gen {
                        fallback_to_full = true;
                    }
                }
                Ok(ScanEvent::Finished {
                    generation,
                    result,
                    sorted_by,
                }) => {
                    if generation == current_gen {
                        finished = Some(PendingFinished { result, sorted_by });
                        break;
                    } else if let Ok(t) = result {
                        drop_tree_async(Some(t));
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }

        let is_first = !active.first_snapshot_applied;

        if let Some(cached) = cached_loaded {
            self.load_cached_tree_into_ui(cached.tree, cached.sorted_by);
            self.spawn_async_baseline_if_needed(false);
            self.cache_status = if cached.has_checkpoints {
                CacheStatus::CheckingChanges
            } else {
                CacheStatus::RefreshingInBackground
            };
            if let Some(ref mut act) = self.active_scan {
                act.first_snapshot_applied = true;
            }
        }

        if fallback_to_full {
            self.cache_status = CacheStatus::RefreshingInBackground;
        }

        if let Some(usn) = usn_finished {
            self.active_scan = None;
            if let Some((stale_snap, _)) = latest_snapshot {
                drop_tree_async(Some(stale_snap));
            }
            self.spawn_async_drives_refresh();
            match usn.outcome {
                SyncOutcome::InstantUpToDate { elapsed_ms } => {
                    self.cache_status = CacheStatus::UpToDateUsn { elapsed_ms };
                    self.save_settings_now();
                }
                SyncOutcome::DeltaPatched {
                    changed_dirs,
                    elapsed_ms,
                } => {
                    if let Some(tree) = usn.tree {
                        self.apply_incoming_tree(tree, usn.sorted_by, true, false);
                        self.spawn_async_baseline_if_needed(true);
                    }
                    self.cache_status = CacheStatus::SyncedUsn {
                        changed_dirs,
                        elapsed_ms,
                    };
                }
                SyncOutcome::FullRescan => {
                    self.cache_status = CacheStatus::None;
                }
            }
        } else if let Some(done) = finished {
            self.active_scan = None;
            if let Some((stale_snap, _)) = latest_snapshot {
                drop_tree_async(Some(stale_snap));
            }
            self.cache_status = CacheStatus::None;
            match done.result {
                Ok(tree) => {
                    self.apply_incoming_tree(tree, done.sorted_by, true, is_first);
                    self.spawn_async_baseline_if_needed(false);
                    self.spawn_async_drives_refresh();
                }
                Err(err) => {
                    if !err.to_ascii_lowercase().contains("cancel") {
                        self.show_toast(format!("Sync failed: {err}"), true);
                    } else {
                        self.show_toast("Sync stopped.", false);
                    }
                }
            }
        } else if let Some((snap, sorted_by)) = latest_snapshot {
            let preserve_existing = matches!(
                self.cache_status,
                CacheStatus::RefreshingInBackground | CacheStatus::CheckingChanges
            ) || self.tree.as_ref().is_some_and(|t| !t.stats.is_partial);
            if preserve_existing {
                drop_tree_async(Some(snap));
            } else {
                if let Some(ref mut act) = self.active_scan {
                    act.first_snapshot_applied = true;
                }
                self.apply_incoming_tree(snap, sorted_by, false, is_first);
            }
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
        self.tree_view.set_single_selection(id, None);

        let path = tree.full_path(id);
        let is_dir = node.is_dir;
        let name = node.name.clone();

        let (tx, rx) = mpsc::channel();
        self.context_menu_rx = Some(rx);

        std::thread::spawn(move || {
            let result = context_menu::show_native_context_menu(&path, is_dir);
            let _ = tx.send(ContextMenuReply::Single(NativeMenuReply {
                node_id: id,
                path,
                name,
                is_dir,
                result,
            }));
        });
    }

    fn open_native_context_menu_multi(&mut self, ids: &[NodeId]) {
        if self.context_menu_rx.is_some() {
            return;
        }
        let Some(ref tree) = self.tree else {
            return;
        };
        let items: Vec<(NodeId, PathBuf, String)> = ids
            .iter()
            .copied()
            .filter_map(|id| {
                if tree.is_virtual_node(id) {
                    return None;
                }
                let node = tree.get(id)?;
                Some((id, tree.full_path(id), node.name.clone()))
            })
            .collect();
        if items.is_empty() {
            return;
        }
        if items.len() == 1 {
            self.open_native_context_menu(items[0].0);
            return;
        }

        let paths: Vec<PathBuf> = items.iter().map(|(_, p, _)| p.clone()).collect();
        let (tx, rx) = mpsc::channel();
        self.context_menu_rx = Some(rx);

        std::thread::spawn(move || {
            let result = context_menu::show_native_context_menu_multi(&paths);
            let _ = tx.send(ContextMenuReply::Multi { items, result });
        });
    }

    fn poll_context_menu(&mut self, ctx: &egui::Context) {
        let Some(ref rx) = self.context_menu_rx else {
            return;
        };
        match rx.try_recv() {
            Ok(reply) => {
                self.context_menu_rx = None;
                match reply {
                    ContextMenuReply::Single(single) => self.handle_native_menu_reply(ctx, single),
                    ContextMenuReply::Multi { items, result } => {
                        self.handle_multi_menu_reply(ctx, items, result);
                    }
                }
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.context_menu_rx = None;
            }
        }
    }

    fn copy_nodes_paths(&mut self, ctx: &egui::Context, ids: &[NodeId]) {
        let Some(ref tree) = self.tree else {
            return;
        };
        let paths: Vec<String> = ids
            .iter()
            .copied()
            .filter(|&id| tree.get(id).is_some() && !tree.is_virtual_node(id))
            .map(|id| tree.full_path(id).to_string_lossy().to_string())
            .collect();
        if paths.is_empty() {
            return;
        }
        let joined = paths.join("\n");
        ctx.copy_text(joined);
        if paths.len() == 1 {
            self.show_toast(format!("Copied: {}", paths[0]), false);
        } else {
            self.show_toast(format!("Copied {} paths", paths.len()), false);
        }
    }

    fn remove_paths_from_tree(
        &mut self,
        targets: &[(Option<NodeId>, PathBuf)],
        refresh_drives: bool,
    ) -> usize {
        let mut removed_count = 0usize;
        if let Some(ref mut tree_arc) = self.tree {
            let tree = Arc::make_mut(tree_arc);
            for (hint_id, path) in targets {
                let target_id = hint_id
                    .and_then(|nid| {
                        tree.get(nid)
                            .filter(|_| tree.full_path(nid) == *path)
                            .map(|_| nid)
                    })
                    .or_else(|| tree.find_by_path(path))
                    .or_else(|| find_node_by_full_path(tree, path));

                if let Some(nid) = target_id {
                    let parent = tree.get(nid).and_then(|n| n.parent);
                    if tree.remove_node_from_tree(nid) {
                        self.tree_view.selected_nodes.remove(&nid);
                        if self.tree_view.selected == Some(nid) {
                            self.tree_view.selected = self
                                .tree_view
                                .selected_nodes
                                .iter()
                                .copied()
                                .next()
                                .or(parent)
                                .or(Some(tree.root));
                        }
                        removed_count += 1;
                    }
                }
            }
            if removed_count > 0 {
                self.invalidate_presynced_cache();
                if let Some(sel) = self.tree_view.selected {
                    self.tree_view.selected_nodes.insert(sel);
                }
                self.baseline_user_mutated = true;
                self.tree_gen = self.tree_gen.wrapping_add(1);
                self.tree_view.mark_dirty();
                let deleted_paths: Vec<PathBuf> = targets.iter().map(|(_, p)| p.clone()).collect();
                self.ai_advisor.remove_deleted_paths(&deleted_paths);
                self.ai_advisor.report_tree_gen = self.tree_gen;
            }
        }
        if removed_count > 0 && refresh_drives {
            self.spawn_async_drives_refresh();
        }
        removed_count
    }

    fn request_delete_nodes(&mut self, ids: &[NodeId]) {
        if self.active_delete.is_some() {
            self.show_toast("A deletion is already in progress.", false);
            return;
        }
        let Some(ref tree) = self.tree else {
            return;
        };
        let id_set: std::collections::HashSet<NodeId> = ids.iter().copied().collect();
        let top_ids = non_overlapping_selected_nodes(tree, &id_set);

        let mut items: Vec<(NodeId, PathBuf, String, u64)> = Vec::new();
        let mut skipped_roots = 0usize;
        for id in top_ids {
            let Some(node) = tree.get(id) else {
                continue;
            };
            let path = tree.full_path(id);
            if is_drive_root_path(&path) {
                skipped_roots += 1;
                continue;
            }
            items.push((id, path, node.name.clone(), node.allocated));
        }

        if items.is_empty() {
            if skipped_roots > 0 {
                self.show_toast("Cannot delete a drive root.", true);
            }
            return;
        }

        let total_allocated = items
            .iter()
            .fold(0u64, |acc, (_, _, _, alloc)| acc.saturating_add(*alloc));
        self.pending_delete = Some(PendingDeleteModal {
            items,
            total_allocated,
        });
    }

    fn start_gentle_delete_items(&mut self, items: Vec<(NodeId, PathBuf, String, u64)>) {
        if items.is_empty() {
            return;
        }
        let total_items = items.len();
        let total_bytes = items
            .iter()
            .fold(0u64, |acc, (_, _, _, alloc)| acc.saturating_add(*alloc));
        let reqs: Vec<DeleteRequestItem> = items
            .into_iter()
            .map(|(nid, path, name, allocated)| DeleteRequestItem {
                node_id: Some(nid),
                path,
                name,
                allocated,
            })
            .collect();
        let handle = scanner::start_gentle_delete(reqs);
        self.active_delete = Some(ActiveDeleteState::new(handle, total_items, total_bytes));
    }

    fn poll_delete(&mut self, dt: f32) {
        let mut removed_targets: Vec<(Option<NodeId>, PathBuf)> = Vec::new();
        let mut finished_info: Option<(usize, usize, u64, bool)> = None;
        let mut disconnected = false;

        if let Some(ref mut state) = self.active_delete {
            state.step_animation(dt);
            loop {
                match state.handle.rx.try_recv() {
                    Ok(DeleteEvent::Progress {
                        completed_units,
                        total_units,
                        bytes_freed,
                        total_bytes,
                        current_name,
                        current_path,
                        deleted_files,
                        skipped_count,
                    }) => {
                        state.completed_units = completed_units;
                        state.total_units = total_units.max(1);
                        state.bytes_freed = bytes_freed;
                        state.total_bytes = total_bytes;
                        state.current_name = current_name;
                        state.current_path = current_path;
                        state.deleted_files = deleted_files;
                        state.skipped_count = skipped_count;
                        state.waiting_elevation = None;
                    }
                    Ok(DeleteEvent::ItemRemoved {
                        node_id,
                        path,
                        freed_bytes: _,
                    }) => {
                        removed_targets.push((node_id, path));
                    }
                    Ok(DeleteEvent::NeedDecision(prompt)) => {
                        state.waiting_elevation = None;
                        state.active_prompt = Some(prompt);
                        state.prompt_apply_all = false;
                    }
                    Ok(DeleteEvent::WaitingElevation { count }) => {
                        state.waiting_elevation = Some(count);
                    }
                    Ok(DeleteEvent::Finished {
                        deleted_items,
                        skipped_items,
                        freed_bytes,
                        cancelled,
                    }) => {
                        finished_info =
                            Some((deleted_items, skipped_items, freed_bytes, cancelled));
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }

        if !removed_targets.is_empty() {
            self.remove_paths_from_tree(&removed_targets, false);
        }

        if let Some((deleted_items, skipped_items, freed_bytes, cancelled)) = finished_info {
            self.active_delete = None;
            if deleted_items > 0 {
                self.spawn_async_drives_refresh();
            }
            let unit = self.settings.unit;
            if cancelled {
                self.show_toast("Deletion cancelled.", false);
            } else if skipped_items > 0 {
                self.show_toast(
                    format!(
                        "Freed {} ({deleted_items} deleted, {skipped_items} skipped)",
                        format_bytes(freed_bytes, unit)
                    ),
                    false,
                );
            } else if freed_bytes > 0 {
                self.show_toast(
                    format!(
                        "Moved to Recycle Bin — freed {}",
                        format_bytes(freed_bytes, unit)
                    ),
                    false,
                );
            } else if deleted_items > 0 {
                self.show_toast(
                    format!("Moved {deleted_items} item(s) to Recycle Bin"),
                    false,
                );
            }
        } else if disconnected {
            self.active_delete = None;
        }
    }

    fn handle_multi_menu_reply(
        &mut self,
        ctx: &egui::Context,
        items: Vec<(NodeId, PathBuf, String)>,
        result: Result<MultiMenuResult, String>,
    ) {
        match result {
            Ok(MultiMenuResult::Cancelled) => {}
            Ok(MultiMenuResult::CopyAllPaths) => {
                let paths: Vec<String> = items
                    .iter()
                    .map(|(_, p, _)| p.to_string_lossy().to_string())
                    .collect();
                if !paths.is_empty() {
                    ctx.copy_text(paths.join("\n"));
                    if paths.len() == 1 {
                        self.show_toast(format!("Copied: {}", paths[0]), false);
                    } else {
                        self.show_toast(format!("Copied {} paths", paths.len()), false);
                    }
                }
            }
            Ok(MultiMenuResult::DeleteAllToRecycleBin) => {
                let ids: Vec<NodeId> = items.iter().map(|(id, _, _)| *id).collect();
                self.request_delete_nodes(&ids);
            }
            Ok(MultiMenuResult::ShellCommandInvoked { removed_paths }) => {
                if !removed_paths.is_empty() {
                    let targets: Vec<(Option<NodeId>, PathBuf)> = removed_paths
                        .iter()
                        .map(|rp| {
                            let hint = items
                                .iter()
                                .find(|(_, p, _)| {
                                    p.to_string_lossy()
                                        .eq_ignore_ascii_case(&rp.to_string_lossy())
                                })
                                .map(|(id, _, _)| *id);
                            (hint, rp.clone())
                        })
                        .collect();
                    let removed = self.remove_paths_from_tree(&targets, true);
                    if removed == 1 {
                        let name = removed_paths[0]
                            .file_name()
                            .map(|s| s.to_string_lossy().to_string())
                            .unwrap_or_else(|| removed_paths[0].to_string_lossy().to_string());
                        self.show_toast(format!("Removed '{name}'"), false);
                    } else if removed > 1 {
                        self.show_toast(format!("Removed {removed} items"), false);
                    }
                }
            }
            Err(err) => {
                self.show_toast(format!("Context menu error: {err}"), true);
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
                self.start_scan_internal(target, None, true);
            }
            Ok(NativeMenuResult::Custom(BoughByteMenuAction::FocusInTreemap)) => {}
            Ok(NativeMenuResult::Custom(BoughByteMenuAction::AskAi)) => {
                self.tree_view.selected = Some(reply.node_id);
                self.tree_view.selected_nodes.clear();
                self.tree_view.selected_nodes.insert(reply.node_id);
                self.start_ai_inspect_item(reply.node_id);
            }
            Ok(NativeMenuResult::Custom(BoughByteMenuAction::CopyFullPath)) => {
                let s = reply.path.to_string_lossy().to_string();
                ctx.copy_text(s.clone());
                self.show_toast(format!("Copied: {s}"), false);
            }
            Ok(NativeMenuResult::Custom(BoughByteMenuAction::Delete)) => {
                self.request_delete_nodes(&[reply.node_id]);
            }
            Ok(NativeMenuResult::ShellCommandInvoked {
                path_exists_after: false,
            }) => {
                // Item was deleted or moved by the shell command — remove from tree immediately!
                let removed =
                    self.remove_paths_from_tree(&[(Some(reply.node_id), reply.path)], true);
                if removed > 0 {
                    self.show_toast(format!("Removed '{}'", reply.name), false);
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
        // Use fast USN delta sync first when available (milliseconds!), falling back
        // seamlessly to the staged full scan whenever a full refresh is needed.
        let use_fast_delta = self.settings.enable_scan_cache;
        match self.current_target.clone() {
            Some(ScanTarget::Path(p)) => self.start_scan_internal(p, None, !use_fast_delta),
            Some(ScanTarget::AllDisks) => self.start_scan_all_disks_internal(!use_fast_delta),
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
        let mut next_lang: Option<AppLanguage> = None;
        let lang = self.settings.language;

        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(28.0);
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
                    RichText::new(tr(lang, TextKey::AppTitle).as_ref())
                        .strong()
                        .size(22.0)
                        .color(palette.text_primary),
                );
                ui.add_space(5.0);
                let subtitle = if self.is_elevated {
                    tr(lang, TextKey::SubtitleAdmin)
                } else {
                    tr(lang, TextKey::SubtitleUser)
                };
                ui.label(
                    RichText::new(subtitle.as_ref())
                        .size(13.0)
                        .color(palette.text_secondary),
                );
                ui.add_space(22.0);

                // Drive cards grid
                let active_bg_key = self
                    .bg_presync
                    .as_ref()
                    .and_then(|bg| bg.active_drive_key.as_deref());
                let max_row_w = ui.available_width().min(790.0);
                ui.allocate_ui(Vec2::new(max_row_w, 0.0), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(14.0, 14.0);
                        for drive in &self.drives {
                            let dkey = cache::cache_key_for_path(&drive.path);
                            let presync_state = if self.presynced_drives.contains_key(&dkey) {
                                DrivePresyncState::Ready
                            } else if active_bg_key == Some(dkey.as_str()) {
                                DrivePresyncState::Syncing
                            } else {
                                DrivePresyncState::Idle
                            };
                            if drive_card(ui, drive, lang, palette, presync_state) {
                                scan_drive = Some(drive.path.clone());
                            }
                        }
                    });
                });

                // Subtle, unobtrusive background auto-sync status pill
                if !self.drives.is_empty()
                    && (self.bg_presync.is_some() || !self.presynced_drives.is_empty())
                {
                    ui.add_space(12.0);
                    let ready_count = self.presynced_drives.len().min(self.drives.len());
                    let total_drives = self.drives.len();
                    let is_bg_running = self.bg_presync.is_some();
                    Frame::NONE
                        .fill(palette.bg_elevated)
                        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::symmetric(12, 4))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                if is_bg_running {
                                    ui.add(egui::Spinner::new().size(11.0).color(palette.accent));
                                    ui.label(
                                        RichText::new(format!(
                                            "{} ({ready_count}/{total_drives})",
                                            tr(lang, TextKey::BgSyncingStatus)
                                        ))
                                        .size(11.2)
                                        .color(palette.text_secondary),
                                    );
                                } else {
                                    let (dot_rect, _) = ui.allocate_exact_size(
                                        Vec2::new(8.0, 8.0),
                                        Sense::hover(),
                                    );
                                    ui.painter().circle_filled(
                                        dot_rect.center(),
                                        3.5,
                                        palette.success,
                                    );
                                    ui.label(
                                        RichText::new(tr(lang, TextKey::BgSyncReadyStatus).as_ref())
                                            .size(11.2)
                                            .color(palette.success),
                                    );
                                }
                            });
                        });
                }

                ui.add_space(20.0);

                // Primary Actions Row: Scan All Disks (This PC) + Browse Folder...
                let row_w = if !self.drives.is_empty() {
                    404.0
                } else {
                    180.0
                };
                ui.allocate_ui(Vec2::new(row_w, 36.0), |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;

                        if !self.drives.is_empty() {
                            let all_btn = egui::Button::new(
                                RichText::new(tr(lang, TextKey::SyncAllDisksBtn).as_ref())
                                    .strong()
                                    .size(13.0)
                                    .color(palette.accent_btn_fg),
                            )
                            .fill(palette.accent_btn_bg)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(7))
                            .min_size(Vec2::new(208.0, 36.0));
                            if ui.add(all_btn).clicked() {
                                do_all_disks = true;
                            }
                        }

                        let browse_btn = egui::Button::new(
                            RichText::new(tr(lang, TextKey::BrowseFolderBtn).as_ref())
                                .strong()
                                .size(13.0)
                                .color(if self.drives.is_empty() {
                                    palette.accent_btn_fg
                                } else {
                                    palette.text_primary
                                }),
                        )
                        .fill(if self.drives.is_empty() {
                            palette.accent_btn_bg
                        } else {
                            palette.bg_elevated
                        })
                        .stroke(if self.drives.is_empty() {
                            Stroke::NONE
                        } else {
                            Stroke::new(1.0_f32, palette.border_strong)
                        })
                        .corner_radius(CornerRadius::same(7))
                        .min_size(Vec2::new(172.0, 36.0));
                        if ui.add(browse_btn).clicked() {
                            do_browse = true;
                        }
                    });
                });

                ui.add_space(26.0);

                // Clean Quick Language Switcher Pill Strip (10 Languages, Default English)
                let lang_strip_w = ui.available_width().min(660.0);
                ui.allocate_ui(Vec2::new(lang_strip_w, 0.0), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(5.0, 5.0);
                        for l in AppLanguage::ALL {
                            let active = l == lang;
                            let lbl = shape_for_display(l.native_name());
                            let btn = egui::Button::new(
                                RichText::new(lbl.as_ref()).size(11.2).color(if active {
                                    palette.accent
                                } else {
                                    palette.text_muted
                                }),
                            )
                            .fill(if active {
                                palette.accent_soft
                            } else {
                                palette.bg_elevated
                            })
                            .stroke(Stroke::new(
                                1.0_f32,
                                if active {
                                    palette.accent.gamma_multiply(0.55)
                                } else {
                                    palette.border_subtle
                                },
                            ))
                            .corner_radius(CornerRadius::same(12))
                            .min_size(Vec2::new(0.0, 22.0));
                            if ui.add(btn).clicked() && !active {
                                next_lang = Some(l);
                            }
                        }
                    });
                });
            });
        });

        if let Some(l) = next_lang {
            self.settings.language = l;
            self.save_settings_now();
        }
        if do_all_disks {
            self.start_scan_all_disks();
        } else if let Some(p) = scan_drive {
            self.start_scan(p);
        } else if do_browse {
            self.browse_and_scan();
        }
    }

    fn render_welcome_setup_modal(
        &mut self,
        ctx: &egui::Context,
        logo_tex: &egui::TextureHandle,
        palette: &Palette,
    ) {
        if !self.show_welcome_modal {
            return;
        }

        let lang = self.settings.language;
        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("welcome_modal_scrim"))
            .fixed_pos(screen.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(screen.size(), Sense::click());
                let alpha = if palette.mode == ThemeMode::Dark {
                    165
                } else {
                    90
                };
                ui.painter().rect_filled(
                    rect,
                    CornerRadius::ZERO,
                    Color32::from_black_alpha(alpha),
                );
            });

        let mut finish = false;
        let mut selected_lang: Option<AppLanguage> = None;
        let mut selected_theme: Option<ThemeMode> = None;
        let mut always_admin = self.settings.always_run_as_admin;

        let modal_w = (screen.width() - 48.0).clamp(340.0, 470.0);

        egui::Area::new(egui::Id::new("welcome_setup_modal"))
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(palette.bg_elevated)
                    .stroke(Stroke::new(1.0_f32, palette.border_strong))
                    .corner_radius(CornerRadius::same(14))
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 12],
                        blur: 32,
                        spread: 0,
                        color: Color32::from_black_alpha(if palette.mode == ThemeMode::Dark {
                            185
                        } else {
                            70
                        }),
                    })
                    .inner_margin(Margin::same(22))
                    .show(ui, |ui| {
                        ui.set_width(modal_w);

                        // Header with Logo + Title
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            let (icon_rect, _) =
                                ui.allocate_exact_size(Vec2::new(40.0, 40.0), Sense::hover());
                            ui.painter().image(
                                logo_tex.id(),
                                icon_rect,
                                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                Color32::WHITE,
                            );
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(
                                    RichText::new(tr(lang, TextKey::WelcomeTitle).as_ref())
                                        .strong()
                                        .size(17.0)
                                        .color(palette.text_primary),
                                );
                                ui.label(
                                    RichText::new(tr(lang, TextKey::WelcomeSubtitle).as_ref())
                                        .size(11.8)
                                        .color(palette.text_secondary),
                                );
                            });
                        });

                        ui.add_space(16.0);

                        // 1. Language Picker (10 Languages, Default English)
                        ui.label(
                            RichText::new(tr(lang, TextKey::WelcomeChooseLang).as_ref())
                                .strong()
                                .size(12.2)
                                .color(palette.text_primary),
                        );
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                            for l in AppLanguage::ALL {
                                let active = l == lang;
                                let lbl = shape_for_display(l.native_name());
                                let btn = egui::Button::new(
                                    RichText::new(lbl.as_ref()).size(12.0).color(if active {
                                        palette.accent_btn_fg
                                    } else {
                                        palette.text_primary
                                    }),
                                )
                                .fill(if active {
                                    palette.accent_btn_bg
                                } else {
                                    palette.bg_panel
                                })
                                .stroke(Stroke::new(
                                    1.0_f32,
                                    if active {
                                        palette.accent
                                    } else {
                                        palette.border_subtle
                                    },
                                ))
                                .corner_radius(CornerRadius::same(7))
                                .min_size(Vec2::new(74.0, 28.0));
                                if ui.add(btn).clicked() {
                                    selected_lang = Some(l);
                                }
                            }
                        });

                        ui.add_space(14.0);

                        // 2. Theme Picker (Dark / Light)
                        ui.label(
                            RichText::new(tr(lang, TextKey::WelcomeChooseTheme).as_ref())
                                .strong()
                                .size(12.2)
                                .color(palette.text_primary),
                        );
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            for (mode, key) in [
                                (ThemeMode::Dark, TextKey::Dark),
                                (ThemeMode::Light, TextKey::Light),
                            ] {
                                let active = self.settings.theme == mode;
                                let btn = egui::Button::new(
                                    RichText::new(tr(lang, key).as_ref())
                                        .strong()
                                        .size(12.2)
                                        .color(if active {
                                            palette.accent
                                        } else {
                                            palette.text_secondary
                                        }),
                                )
                                .fill(if active {
                                    palette.accent_soft
                                } else {
                                    palette.bg_panel
                                })
                                .stroke(Stroke::new(
                                    1.0_f32,
                                    if active {
                                        palette.accent
                                    } else {
                                        palette.border_subtle
                                    },
                                ))
                                .corner_radius(CornerRadius::same(7))
                                .min_size(Vec2::new(110.0, 30.0));
                                if ui.add(btn).clicked() {
                                    selected_theme = Some(mode);
                                }
                            }
                        });

                        // 3. Optional Admin Speed Checkbox
                        if !self.is_elevated {
                            ui.add_space(12.0);
                            Frame::NONE
                                .fill(palette.bg_panel)
                                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                .corner_radius(CornerRadius::same(7))
                                .inner_margin(Margin::symmetric(10, 8))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.checkbox(
                                        &mut always_admin,
                                        RichText::new(tr(lang, TextKey::AlwaysRunAsAdmin).as_ref())
                                            .size(12.0)
                                            .color(palette.text_primary),
                                    );
                                });
                        }

                        ui.add_space(18.0);

                        // Primary Start Button
                        let start_btn = egui::Button::new(
                            RichText::new(tr(lang, TextKey::WelcomeStartBtn).as_ref())
                                .strong()
                                .size(13.2)
                                .color(palette.accent_btn_fg),
                        )
                        .fill(palette.accent_btn_bg)
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(8))
                        .min_size(Vec2::new(ui.available_width(), 36.0));
                        if ui.add(start_btn).clicked()
                            || ui.input(|i| i.key_pressed(egui::Key::Enter))
                        {
                            finish = true;
                        }
                    });
            });

        if let Some(l) = selected_lang
            && self.settings.language != l
        {
            self.settings.language = l;
            self.save_settings_now();
            if self.tree.is_some() && self.active_scan.is_none() {
                self.run_local_audit_async();
            }
        }
        if let Some(mode) = selected_theme
            && self.settings.theme != mode
        {
            self.settings.theme = mode;
            scanner::set_native_menu_dark_mode(mode == ThemeMode::Dark);
            self.theme_applied = None;
            self.save_settings_now();
        }
        if always_admin != self.settings.always_run_as_admin {
            self.settings.always_run_as_admin = always_admin;
            self.save_settings_now();
        }
        if finish {
            self.settings.onboarding_completed = true;
            self.settings.admin_prompt_dismissed = true;
            self.show_welcome_modal = false;
            self.show_admin_modal = false;
            self.save_settings_now();
            if self.settings.always_run_as_admin && !self.is_elevated {
                self.relaunch_as_admin();
            }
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
                                    RichText::new(
                                        tr(self.settings.language, TextKey::AdminModalTitle)
                                            .as_ref(),
                                    )
                                    .strong()
                                    .size(15.5)
                                    .color(palette.text_primary),
                                );
                                ui.label(
                                    RichText::new(
                                        tr(self.settings.language, TextKey::AdminModalSubtitle)
                                            .as_ref(),
                                    )
                                    .size(11.5)
                                    .color(palette.accent),
                                );
                            });
                        });

                        ui.add_space(12.0);

                        ui.label(
                            RichText::new(
                                tr(self.settings.language, TextKey::AdminModalBody).as_ref(),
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
                                    RichText::new(
                                        tr(self.settings.language, TextKey::RememberChoice)
                                            .as_ref(),
                                    )
                                    .size(12.5)
                                    .color(palette.text_primary),
                                );
                            });

                        ui.add_space(18.0);

                        // Action buttons
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;

                            let primary_btn = egui::Button::new(
                                RichText::new(
                                    tr(self.settings.language, TextKey::RestartAsAdmin).as_ref(),
                                )
                                .strong()
                                .size(12.5)
                                .color(palette.accent_btn_fg),
                            )
                            .fill(palette.accent_btn_bg)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(7))
                            .min_size(Vec2::new(172.0, 32.0));
                            if ui.add(primary_btn).clicked() {
                                do_elevate = true;
                            }

                            let secondary_btn = egui::Button::new(
                                RichText::new(
                                    tr(self.settings.language, TextKey::ContinueWithoutAdmin)
                                        .as_ref(),
                                )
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
                self.save_settings_now();
            }
            self.show_admin_modal = false;
            self.relaunch_as_admin();
        } else if do_continue {
            if self.admin_modal_remember {
                self.settings.admin_prompt_dismissed = true;
                self.save_settings_now();
            }
            self.show_admin_modal = false;
        }
    }

    fn render_delete_confirmation_modal(&mut self, ctx: &egui::Context, palette: &Palette) {
        let Some(ref pending) = self.pending_delete else {
            return;
        };

        let count = pending.items.len();
        let total_allocated = pending.total_allocated;
        let preview_names: Vec<(String, u64)> = pending
            .items
            .iter()
            .take(6)
            .map(|(_, _, name, alloc)| (name.clone(), *alloc))
            .collect();
        let extra_count = count.saturating_sub(preview_names.len());

        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("delete_modal_scrim"))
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

        let mut confirm = false;
        let mut cancel = false;

        egui::Area::new(egui::Id::new("delete_confirmation_modal"))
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
                        ui.set_width(400.0);

                        let title = if count == 1 {
                            tr(self.settings.language, TextKey::DeleteConfirmSingle).into_owned()
                        } else {
                            format!(
                                "{} ({count})",
                                tr(self.settings.language, TextKey::DeleteConfirmMulti)
                            )
                        };
                        ui.label(
                            RichText::new(title)
                                .strong()
                                .size(15.5)
                                .color(palette.text_primary),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!(
                                "Total allocated size: {}  •  You can restore deleted items from the Windows Recycle Bin.",
                                format_bytes(total_allocated, self.settings.unit)
                            ))
                            .size(12.2)
                            .color(palette.text_secondary),
                        );
                        ui.add_space(12.0);

                        Frame::NONE
                            .fill(palette.bg_panel)
                            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                            .corner_radius(CornerRadius::same(7))
                            .inner_margin(Margin::symmetric(12, 8))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.spacing_mut().item_spacing.y = 4.0;
                                for (name, alloc) in &preview_names {
                                    ui.horizontal(|ui| {
                                        let shaped = shape_for_display(name);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(shaped.as_ref())
                                                    .size(12.2)
                                                    .color(palette.text_primary),
                                            )
                                            .truncate(),
                                        );
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(format_bytes(
                                                        *alloc,
                                                        self.settings.unit,
                                                    ))
                                                    .monospace()
                                                    .size(11.5)
                                                    .color(palette.text_muted),
                                                );
                                            },
                                        );
                                    });
                                }
                                if extra_count > 0 {
                                    ui.label(
                                        RichText::new(format!("... and {extra_count} more"))
                                            .italics()
                                            .size(11.5)
                                            .color(palette.text_muted),
                                    );
                                }
                            });

                        ui.add_space(16.0);

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;

                            let del_btn = egui::Button::new(
                                RichText::new(
                                    tr(self.settings.language, TextKey::MoveToRecycleBin).as_ref(),
                                )
                                .strong()
                                .size(12.5)
                                .color(Color32::WHITE),
                            )
                            .fill(palette.danger)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(7))
                            .min_size(Vec2::new(152.0, 32.0));
                            if ui.add(del_btn).clicked()
                                || ui.input(|i| i.key_pressed(egui::Key::Enter))
                            {
                                confirm = true;
                            }

                            let cancel_btn = egui::Button::new(
                                RichText::new(
                                    tr(self.settings.language, TextKey::Cancel).as_ref(),
                                )
                                .size(12.5)
                                .color(palette.text_secondary),
                            )
                            .fill(palette.bg_panel)
                            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                            .corner_radius(CornerRadius::same(7))
                            .min_size(Vec2::new(88.0, 32.0));
                            if ui.add(cancel_btn).clicked()
                                || ui.input(|i| i.key_pressed(egui::Key::Escape))
                            {
                                cancel = true;
                            }
                        });
                    });
            });

        if confirm {
            if let Some(modal) = self.pending_delete.take() {
                self.start_gentle_delete_items(modal.items);
            }
        } else if cancel {
            self.pending_delete = None;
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
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Cancel any running background workers immediately so nothing lingers.
        if let Some(active) = self.active_scan.take() {
            active.progress.cancel();
        }
        self.cancel_bg_presync();
        if let Some(del) = self.active_delete.take() {
            del.handle.cancel();
        }
        if self.pending_settings_save_at.is_some() {
            self.save_settings_now();
        }
        // Skip millions of redundant heap `free()` calls right before OS process exit so closing
        // the app is instantaneous (< 5ms) while Windows reclaims virtual memory in O(1).
        std::mem::forget(self.tree.take());
        std::mem::forget(std::mem::take(&mut self.presynced_drives));
        std::mem::forget(self.presynced_all_disks.take());
        std::mem::forget(self.baseline.take());
        std::mem::forget(self.ai_advisor.report.take());
        std::mem::forget(std::mem::take(&mut self.tree_view));
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Ultra-smooth instant shutdown: hide the native window on the very frame Close is clicked
        // so the window vanishes immediately while teardown finishes invisibly in the background.
        if ctx.input(|i| i.viewport().close_requested()) && !self.is_closing {
            self.is_closing = true;
            if let Some(ref active) = self.active_scan {
                active.progress.cancel();
            }
            self.cancel_bg_presync();
            if let Some(ref del) = self.active_delete {
                del.handle.cancel();
            }
            self.save_settings_now();
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            return;
        }

        let dt = ctx.input(|i| i.unstable_dt).clamp(0.001, 0.033);

        self.poll_background_init(ctx);
        self.poll_bg_presync();
        self.poll_scan();
        self.poll_delete(dt);
        self.poll_drives_refresh();
        self.poll_context_menu(ctx);
        self.poll_updates();
        self.poll_ai();
        self.track_window_size(ctx);
        self.flush_debounced_settings();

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

        // Global keyboard shortcuts: Ctrl+F focuses filter, F5 refreshes scan, Ctrl+/-/0 & Ctrl+Wheel zoom
        let modal_open = self.show_welcome_modal
            || self.show_admin_modal
            || self.feedback_modal.open
            || self.ai_advisor.models_modal_open
            || self.pending_delete.is_some()
            || self
                .active_delete
                .as_ref()
                .is_some_and(|d| d.active_prompt.is_some());
        let focus_filter =
            !modal_open && ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::F));
        let trigger_refresh = !modal_open && ctx.input(|i| i.key_pressed(egui::Key::F5));
        if trigger_refresh && self.active_scan.is_none() {
            self.refresh_current_target();
        }
        let (zoom_in, zoom_out, zoom_reset, ctrl_held, had_pinch, wheel_delta_units) =
            if !modal_open {
                ctx.input_mut(|i| {
                    let ctrl = i.modifiers.ctrl;
                    let mut zin = false;
                    let mut zout = false;
                    let mut zres = false;
                    let mut wheel_units = 0.0_f32;
                    let mut pinch = false;

                    for ev in &i.events {
                        match ev {
                            egui::Event::MouseWheel {
                                unit,
                                delta,
                                modifiers,
                            } if modifiers.ctrl || ctrl => {
                                wheel_units += match unit {
                                    egui::MouseWheelUnit::Point => delta.y,
                                    egui::MouseWheelUnit::Line => delta.y * 40.0,
                                    egui::MouseWheelUnit::Page => delta.y * 120.0,
                                };
                            }
                            egui::Event::Zoom(factor)
                                if factor.is_finite()
                                    && *factor > 0.0
                                    && (*factor - 1.0).abs() > 1e-4 =>
                            {
                                wheel_units += factor.ln() * 300.0;
                                pinch = true;
                            }
                            egui::Event::Key {
                                key,
                                pressed: true,
                                repeat: false,
                                modifiers,
                                ..
                            } if modifiers.ctrl => match key {
                                egui::Key::Plus | egui::Key::Equals => zin = true,
                                egui::Key::Minus => zout = true,
                                egui::Key::Num0 => zres = true,
                                _ => {}
                            },
                            _ => {}
                        }
                    }

                    // Consume scroll deltas while Ctrl is held so TreeView and other ScrollAreas
                    // never scroll simultaneously with Ctrl+Wheel zooming.
                    if ctrl {
                        i.smooth_scroll_delta = Vec2::ZERO;
                        i.raw_scroll_delta = Vec2::ZERO;
                    }

                    (zin, zout, zres, ctrl, pinch, wheel_units)
                })
            } else {
                self.zoom_scroll_accum = 0.0;
                (false, false, false, false, false, 0.0)
            };

        let wheel_steps = accumulate_zoom_scroll(
            &mut self.zoom_scroll_accum,
            wheel_delta_units,
            ctrl_held || had_pinch,
        );

        if zoom_reset {
            self.zoom_scroll_accum = 0.0;
            self.set_ui_zoom(ctx, 1.0, true);
        } else if zoom_in {
            self.zoom_scroll_accum = 0.0;
            self.set_ui_zoom(
                ctx,
                self.settings.ui_zoom + AppSettings::UI_ZOOM_KEY_STEP,
                false,
            );
        } else if zoom_out {
            self.zoom_scroll_accum = 0.0;
            self.set_ui_zoom(
                ctx,
                self.settings.ui_zoom - AppSettings::UI_ZOOM_KEY_STEP,
                false,
            );
        } else if wheel_steps != 0 {
            let delta = wheel_steps as f32 * AppSettings::UI_ZOOM_WHEEL_STEP;
            self.set_ui_zoom(ctx, self.settings.ui_zoom + delta, false);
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
                    is_scanning,
                    progress: progress_snap.as_ref(),
                    is_elevated: self.is_elevated,
                    size_unit: self.settings.unit,
                    group_files: self.tree_view.group_files,
                    show_right_panel: self.settings.show_right_panel,
                    visible_columns: self.settings.visible_columns,
                    ui_zoom: self.settings.ui_zoom,
                    enable_scan_cache: self.settings.enable_scan_cache,
                    cache_bytes: self.cached_cache_bytes,
                    explorer_context_menu: self.settings.explorer_context_menu,
                    always_run_as_admin: self.settings.always_run_as_admin,
                    has_tree: self.tree.is_some(),
                    focus_filter,
                    theme_mode: self.settings.theme,
                    lang: self.settings.language,
                    update_status: &self.update_status,
                };
                toolbar_action = show_toolbar(ui, &palette, &tb_state, &mut self.filter_text);
                banner_action = self.update_banner.show(
                    ui,
                    &self.update_status,
                    &palette,
                    self.settings.language,
                );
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
            ToolbarAction::SetSizeUnit(u) => {
                self.settings.unit = u;
                self.save_settings_now();
            }
            ToolbarAction::ExpandToLevel(lvl) => {
                if let Some(ref tree) = self.tree {
                    self.tree_view.expand_to_level(tree, lvl);
                }
            }
            ToolbarAction::ToggleGroupFiles => {
                self.tree_view.group_files = !self.tree_view.group_files;
                self.settings.group_files = self.tree_view.group_files;
                self.save_settings_now();
                self.tree_view.mark_dirty();
            }
            ToolbarAction::SetShowRightPanel(show) => {
                self.settings.show_right_panel = show;
                self.save_settings_now();
                if show {
                    self.ensure_local_audit_fresh();
                }
            }
            ToolbarAction::OpenAiModelsModal => {
                self.ai_advisor.models_modal_open = true;
            }
            ToolbarAction::SetVisibleColumns(cols) => {
                self.settings.visible_columns = cols;
                self.save_settings_now();
            }
            ToolbarAction::ResetColumnWidths => {
                self.settings.column_widths = ColumnWidths::default();
                self.save_settings_now();
                self.show_toast("Column widths reset to defaults.", false);
            }
            ToolbarAction::SetUiZoom(z) => {
                self.zoom_scroll_accum = 0.0;
                self.set_ui_zoom(ctx, z, (z - 1.0).abs() < 0.005);
            }
            ToolbarAction::SetEnableScanCache(enabled) => {
                self.settings.enable_scan_cache = enabled;
                self.save_settings_now();
                if enabled {
                    self.show_toast("Instant Scan Cache (USN Delta) enabled.", false);
                } else {
                    self.show_toast("Instant Scan Cache disabled.", false);
                }
            }
            ToolbarAction::ClearScanCache => match cache::clear_all_cache() {
                Ok(removed) => {
                    self.invalidate_presynced_cache();
                    self.cached_cache_bytes = cache::cache_total_bytes();
                    self.cache_status = CacheStatus::None;
                    let noun = if removed == 1 { "file" } else { "files" };
                    self.show_toast(format!("Cleared scan cache ({removed} {noun})."), false);
                }
                Err(err) => {
                    self.show_toast(format!("Failed to clear scan cache: {err}"), true);
                }
            },
            ToolbarAction::SetTheme(mode) => {
                if self.settings.theme != mode {
                    self.settings.theme = mode;
                    scanner::set_native_menu_dark_mode(mode == ThemeMode::Dark);
                    self.save_settings_now();
                    self.theme_applied = None;
                }
            }
            ToolbarAction::SetLanguage(lang) => {
                if self.settings.language != lang {
                    self.settings.language = lang;
                    self.save_settings_now();
                    if self.tree.is_some() && self.active_scan.is_none() {
                        self.run_local_audit_async();
                    }
                    self.show_toast(format!("Language: {}", lang.native_name()), false);
                }
            }
            ToolbarAction::SetExplorerContextMenu(enabled) => {
                match sync_explorer_context_menu(enabled) {
                    Ok(()) => {
                        self.settings.explorer_context_menu = enabled;
                        self.save_settings_now();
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
                self.save_settings_now();
                if enabled {
                    self.show_toast("BoughByte will start as Administrator next launch.", false);
                } else {
                    self.show_toast("Disabled automatic Administrator startup.", false);
                }
            }
            ToolbarAction::ExportCsv => self.export_tree(false),
            ToolbarAction::ExportJson => self.export_tree(true),
            ToolbarAction::OpenAiAdvisor => {
                let next = !self.settings.show_right_panel;
                self.settings.show_right_panel = next;
                self.save_settings_now();
                if next {
                    self.ensure_local_audit_fresh();
                }
            }
            ToolbarAction::OpenFeedback => self.feedback_modal.open_fresh(),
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
        let session_diff = self.current_session_diff();
        let selection_summary = if self.tree_view.selected_nodes.len() > 1 {
            self.tree
                .as_ref()
                .map(|t| compute_selection_summary(t, &self.tree_view.selected_nodes))
        } else {
            None
        };
        let mut status_action = StatusBarAction::None;
        egui::TopBottomPanel::bottom("status_bar")
            .frame(Frame::NONE.fill(palette.bg_toolbar))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                status_action = show_status_bar(
                    ui,
                    &palette,
                    self.settings.language,
                    self.tree.as_deref(),
                    is_scanning,
                    progress_snap.as_ref(),
                    &self.cache_status,
                    session_diff,
                    selection_summary,
                    self.settings.unit,
                    self.settings.visible_columns.change,
                    self.is_elevated,
                );
            });
        match status_action {
            StatusBarAction::None => {}
            StatusBarAction::RunAsAdmin => self.relaunch_as_admin(),
            StatusBarAction::ToggleChangeColumn => {
                self.settings.visible_columns.change = !self.settings.visible_columns.change;
                self.save_settings_now();
            }
            StatusBarAction::ResetBaseline => {
                if let (Some(tree), Some(target_key)) =
                    (self.tree.as_ref(), self.current_target_key())
                    && !tree.stats.is_partial
                {
                    let tree_arc = Arc::clone(tree);
                    let (tx, rx) = mpsc::channel();
                    self.baseline_rx = Some(rx);
                    std::thread::spawn(move || {
                        let next = ScanBaseline::capture(target_key, &tree_arc);
                        let _ = tx.send(next);
                    });
                }
            }
        }

        // Main Central Area: Empty Dashboard OR Full-Width Tree OR Split View (Tree | AI Assistant)
        let mut tree_action = TreeAction::None;
        let mut ai_advisor_action = AiAdvisorAction::None;
        let mut hide_right_panel_clicked = false;
        let mut splitter_changed = false;

        if self.settings.show_right_panel {
            self.ensure_local_audit_fresh();
        }

        let anim_time = ctx.input(|i| i.time);
        let active_target_key = self.current_target_key();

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
                    let baseline_nodes = self
                        .baseline
                        .as_ref()
                        .filter(|b| active_target_key.as_deref() == Some(b.target_key.as_str()))
                        .map(|b| &b.node_allocated);
                    if let Some(ref tree) = self.tree {
                        let tree_streaming = is_scanning && tree.stats.is_partial;
                        tree_action = self.tree_view.show(
                            &mut left_ui,
                            tree,
                            baseline_nodes,
                            &palette,
                            self.settings.language,
                            self.settings.display_mode,
                            self.settings.unit,
                            self.settings.visible_columns,
                            &mut self.settings.column_widths,
                            &self.filter_text,
                            dt,
                            tree_streaming,
                            !modal_open,
                        );
                    }
                    return;
                }

                // Resizable Split View (Left Directory Tree | Vertical Splitter | Right Analysis Panel)
                let total_w = avail_rect.width().max(400.0);
                let splitter_w = 5.0;
                let avail_split_w = (total_w - splitter_w).max(320.0);
                let min_right_w = AppSettings::MIN_RIGHT_PANEL_WIDTH;
                let max_right_w = (avail_split_w * 0.65).max(min_right_w);
                let desired_right_w = self
                    .settings
                    .right_panel_width
                    .unwrap_or(AppSettings::DEFAULT_RIGHT_PANEL_WIDTH);
                let right_w = desired_right_w.clamp(min_right_w, max_right_w);
                let min_left_w = (avail_split_w - max_right_w).max(240.0);
                let max_left_w = (avail_split_w - min_right_w).max(min_left_w);
                let left_w = (avail_split_w - right_w).clamp(min_left_w, max_left_w);
                let right_w = (avail_split_w - left_w).max(200.0);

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
                    let new_left = (pos.x - avail_rect.left()).clamp(min_left_w, max_left_w);
                    let new_right = (avail_split_w - new_left).clamp(min_right_w, max_right_w);
                    self.settings.right_panel_width = Some(new_right.round());
                    self.settings.split_fraction = (new_left / total_w).clamp(0.28, 0.78);
                    splitter_changed = true;
                }
                if split_resp.drag_stopped() {
                    splitter_changed = true;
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
                let baseline_nodes = self
                    .baseline
                    .as_ref()
                    .filter(|b| active_target_key.as_deref() == Some(b.target_key.as_str()))
                    .map(|b| &b.node_allocated);
                if let Some(ref tree) = self.tree {
                    let tree_streaming = is_scanning && tree.stats.is_partial;
                    tree_action = self.tree_view.show(
                        &mut left_ui,
                        tree,
                        baseline_nodes,
                        &palette,
                        self.settings.language,
                        self.settings.display_mode,
                        self.settings.unit,
                        self.settings.visible_columns,
                        &mut self.settings.column_widths,
                        &self.filter_text,
                        dt,
                        tree_streaming,
                        !modal_open,
                    );
                }

                // Right Pane: Focused, Minimalist AI Assistant (Cleanup + Chat + Close)
                let mut right_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(right_rect)
                        .layout(Layout::top_down(Align::LEFT)),
                );
                right_ui.spacing_mut().item_spacing.y = 0.0;

                if let Some(ref tree) = self.tree {
                    let scan_busy = tree.stats.is_partial || is_scanning;
                    let selected_ctx = self.tree_view.selected.and_then(|nid| {
                        ai::analyzer::build_item_inspect_context(
                            tree,
                            nid,
                            self.settings.ai.unused_days_threshold,
                            self.settings.language.is_rtl(),
                        )
                    });
                    ai_advisor_action = self.ai_advisor.show(
                        &mut right_ui,
                        &palette,
                        self.settings.language,
                        self.settings.unit,
                        selected_ctx.as_ref(),
                        true,
                        scan_busy,
                        anim_time,
                        &mut hide_right_panel_clicked,
                    );
                }
            });

        if splitter_changed {
            self.mark_settings_dirty();
        }
        if hide_right_panel_clicked {
            self.settings.show_right_panel = false;
            self.save_settings_now();
        }

        // Dispatch Tree Actions
        match tree_action {
            TreeAction::None | TreeAction::Select(_) | TreeAction::DrillDownTreemap(_) => {}
            TreeAction::OpenInExplorer(id) => self.open_node_in_explorer(id),
            TreeAction::ShowNativeContextMenu(id) => self.open_native_context_menu(id),
            TreeAction::NativeContextMenuMulti(ids) => self.open_native_context_menu_multi(&ids),
            TreeAction::CopyPaths(ids) => self.copy_nodes_paths(ctx, &ids),
            TreeAction::DeleteNodes(ids) => self.request_delete_nodes(&ids),
            TreeAction::RescanAllDisks => self.start_scan_all_disks_internal(true),
            TreeAction::ExpandAll => {
                if let Some(ref tree) = self.tree {
                    self.tree_view.expand_to_level(tree, usize::MAX);
                }
            }
            TreeAction::SortChanged(col, dir) => {
                self.settings.sort_column = col;
                self.settings.sort_dir = dir;
                self.save_settings_now();
                if let Some(ref mut tree_arc) = self.tree {
                    if tree_arc.nodes.len() > 25_000 {
                        let tree_clone_arc = Arc::clone(tree_arc);
                        let gen_id = self.tree_gen;
                        let (tx, rx) = mpsc::channel();
                        self.sort_rx = Some(rx);
                        std::thread::spawn(move || {
                            let mut sorted = (*tree_clone_arc).clone();
                            sorted.sort_children(col, dir);
                            let _ = tx.send((gen_id, sorted));
                        });
                    } else {
                        Arc::make_mut(tree_arc).sort_children(col, dir);
                        self.tree_view.mark_dirty();
                    }
                }
            }
            TreeAction::ColumnWidthsChanged | TreeAction::ColumnWidthsDragStopped => {
                self.mark_settings_dirty();
            }
            TreeAction::ColumnWidthsReset => {
                self.save_settings_now();
                self.show_toast("Column widths reset to defaults.", false);
            }
        }

        // Optional AI Models modal (opened ONLY from View -> AI Models...)
        let models_modal_action = self.ai_advisor.show_models_modal(
            ctx,
            &palette,
            self.settings.language,
            &mut self.settings.ai,
        );
        if matches!(ai_advisor_action, AiAdvisorAction::None) {
            ai_advisor_action = models_modal_action;
        }

        match ai_advisor_action {
            AiAdvisorAction::None => {}
            AiAdvisorAction::RunDeepAiAudit => self.start_ai_deep_audit(),
            AiAdvisorAction::AskAboutItem(nid) => self.start_ai_inspect_item(nid),
            AiAdvisorAction::SendChat(q) => self.start_ai_chat(q),
            AiAdvisorAction::ClearChat => {
                self.ai_advisor.chat_messages.clear();
            }
            AiAdvisorAction::LocateNode(nid) => {
                if let Some(ref tree) = self.tree {
                    self.tree_view.reveal_and_select(
                        tree,
                        nid,
                        &self.filter_text,
                        self.settings.display_mode,
                    );
                }
            }
            AiAdvisorAction::DeleteNodes(ids) => self.request_delete_nodes(&ids),
            AiAdvisorAction::OpenUrl(url) => {
                ctx.open_url(egui::OpenUrl::new_tab(url));
            }
            AiAdvisorAction::FetchModels => self.start_fetch_ai_models(),
            AiAdvisorAction::TestConnection => self.start_test_ai_connection(),
            AiAdvisorAction::SettingsChanged => {
                self.mark_settings_dirty();
            }
            AiAdvisorAction::CopyText(text) => {
                ctx.copy_text(text);
                self.show_toast("Copied AI response to clipboard", false);
            }
        }

        // Overlays: Gentle Deletion Progress Card, Windows-Style Permission Prompt, Welcome, Admin, Delete Confirm, Feedback & Toast
        if let Some(ref mut del_state) = self.active_delete {
            show_delete_progress_card(
                del_state,
                ctx,
                &palette,
                self.settings.language,
                self.settings.unit,
                anim_time,
            );
            show_delete_prompt_modal(
                del_state,
                ctx,
                &palette,
                self.settings.language,
                self.settings.unit,
            );
        }
        self.render_welcome_setup_modal(ctx, &logo_tex, &palette);
        self.render_admin_startup_modal(ctx, &palette);
        self.render_delete_confirmation_modal(ctx, &palette);
        let feedback_ctx = self.build_feedback_context();
        let feedback_action =
            self.feedback_modal
                .show(ctx, &palette, self.settings.language, feedback_ctx);
        match feedback_action {
            FeedbackAction::None => {}
            FeedbackAction::SubmittedGithub(url) => {
                ctx.open_url(egui::OpenUrl::new_tab(url));
                self.show_toast("Opened feedback form on GitHub", false);
            }
            FeedbackAction::CopiedText(report) => {
                ctx.copy_text(report);
                self.show_toast("Copied feedback text to clipboard", false);
            }
        }
        self.render_toast(ctx, &palette);

        // Silky-smooth 160ms startup fade-in so window reveal never feels harsh or choppy.
        let startup_elapsed = self.startup_started_at.elapsed().as_secs_f32();
        let startup_fading = startup_elapsed < 0.16;
        if startup_fading {
            let t = (startup_elapsed / 0.16).clamp(0.0, 1.0);
            let eased_out = 1.0 - (1.0 - t) * (1.0 - t);
            let alpha = ((1.0 - eased_out) * 235.0).round() as u8;
            if alpha > 0 {
                let screen = ctx.screen_rect();
                egui::Area::new(egui::Id::new("startup_fade_veil"))
                    .fixed_pos(screen.min)
                    .order(egui::Order::Debug)
                    .interactable(false)
                    .show(ctx, |ui| {
                        let c = palette.bg_canvas;
                        ui.painter().rect_filled(
                            screen,
                            CornerRadius::ZERO,
                            Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha),
                        );
                    });
            }
        }

        // Request full 60fps smooth frames while scanning, deleting, startup-fading, OR while any
        // counter/row animation hasn't settled yet; once idle, drop to 0% CPU!
        if self.active_scan.is_some()
            || self.active_delete.is_some()
            || startup_fading
            || self.animated_counters.is_animating()
            || self.tree_view.is_animating()
            || self.ai_rx.is_some()
            || self.ai_models_rx.is_some()
        {
            ctx.request_repaint();
        } else if self.startup_init_rx.is_some()
            || self.bg_presync.is_some()
            || self.fonts_rx.is_some()
            || self.local_audit_rx.is_some()
            || self.baseline_rx.is_some()
            || self.cache_bytes_rx.is_some()
            || self.sort_rx.is_some()
            || self.context_menu_rx.is_some()
            || self.drives_refresh_rx.is_some()
            || matches!(
                self.update_status,
                UpdateStatus::Checking
                    | UpdateStatus::Downloading { .. }
                    | UpdateStatus::Installing
            )
            || self.toast.is_some()
        {
            ctx.request_repaint_after(Duration::from_millis(60));
        } else if let Some(deadline) = self.pending_settings_save_at {
            let wait = deadline
                .saturating_duration_since(Instant::now())
                .max(Duration::from_millis(20));
            ctx.request_repaint_after(wait);
        }
    }
}

fn merge_ai_findings_into_report(existing: &mut Vec<AuditFinding>, ai_findings: Vec<AuditFinding>) {
    for ai_f in ai_findings {
        let ai_path_lower = ai_f.path.to_string_lossy().to_ascii_lowercase();
        if let Some(pos) = existing
            .iter()
            .position(|e| e.path.to_string_lossy().to_ascii_lowercase() == ai_path_lower)
        {
            // Keep stricter safety level between local rule and AI (never relax a Protected warning!)
            let merged_safety = existing[pos].safety.max(ai_f.safety);
            let mut updated = ai_f;
            updated.safety = merged_safety;
            if updated.allocated == 0 {
                updated.allocated = existing[pos].allocated;
                updated.size = existing[pos].size;
                updated.file_count = existing[pos].file_count;
                updated.node_id = updated.node_id.or(existing[pos].node_id);
                updated.days_unused = updated.days_unused.or(existing[pos].days_unused);
            }
            if updated.related_paths.is_empty() {
                updated.related_paths = existing[pos].related_paths.clone();
            }
            if updated.impact.is_empty() {
                updated.impact = existing[pos].impact.clone();
            }
            if updated.app_status.is_none() {
                updated.app_status = existing[pos].app_status.clone();
            }
            if updated.safety != SafetyLevel::Safe {
                updated.selected_for_clean = false;
            }
            existing[pos] = updated;
        } else {
            existing.push(ai_f);
        }
    }

    existing.sort_by(|a, b| {
        a.safety
            .cmp(&b.safety)
            .then_with(|| b.allocated.cmp(&a.allocated))
    });
}

fn drive_card(
    ui: &mut Ui,
    drive: &DriveInfo,
    lang: AppLanguage,
    palette: &Palette,
    presync_state: DrivePresyncState,
) -> bool {
    let size = Vec2::new(248.0, 102.0);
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
        Pos2::new(rect.left() + 14.0, rect.top() + 40.0),
        Pos2::new(rect.right() - 14.0, rect.top() + 48.0),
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
        Pos2::new(rect.left() + 14.0, rect.top() + 66.0),
        egui::Align2::LEFT_CENTER,
        format!(
            "{} {} {}",
            format_bytes(drive.free_bytes, SizeUnit::Auto),
            tr(lang, TextKey::FreeOf),
            format_bytes(drive.total_bytes, SizeUnit::Auto),
        ),
        egui::FontId::proportional(11.5),
        palette.text_secondary,
    );
    ui.painter().text(
        Pos2::new(rect.right() - 14.0, rect.top() + 66.0),
        egui::Align2::RIGHT_CENTER,
        format!("{:.0}%", frac * 100.0),
        egui::FontId::monospace(11.5),
        palette.accent,
    );

    let (footer_text, footer_col) = match presync_state {
        DrivePresyncState::Ready => (tr(lang, TextKey::BgDriveReady), palette.success),
        DrivePresyncState::Syncing => (tr(lang, TextKey::BgDriveSyncing), palette.accent),
        DrivePresyncState::Idle => (
            tr(lang, TextKey::ClickToSync),
            if resp.hovered() {
                palette.accent
            } else {
                palette.text_muted
            },
        ),
    };
    let footer_left = if presync_state == DrivePresyncState::Ready {
        ui.painter().circle_filled(
            Pos2::new(rect.left() + 18.0, rect.bottom() - 15.0),
            3.3,
            palette.success,
        );
        rect.left() + 26.0
    } else {
        rect.left() + 14.0
    };
    ui.painter().text(
        Pos2::new(footer_left, rect.bottom() - 15.0),
        egui::Align2::LEFT_CENTER,
        footer_text.as_ref(),
        egui::FontId::proportional(11.0),
        footer_col,
    );

    resp.on_hover_text(tr(lang, TextKey::ClickToSync).as_ref())
        .clicked()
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
        assert_eq!(def.column_widths, ColumnWidths::default());
        assert_eq!(def.right_panel_width, None);
        assert_eq!(def.right_tab, RightTab::AiAdvisor);
        assert_eq!(def.sort_column, SortColumn::Allocated);
        assert_eq!(def.sort_dir, SortDir::Desc);
        assert_eq!(def.window_size, None);
        assert_eq!(AppSettings::DEFAULT_WINDOW_SIZE, [1040.0, 680.0]);
        assert_eq!(AppSettings::MIN_WINDOW_SIZE, [760.0, 480.0]);
        assert_eq!(AppSettings::DEFAULT_RIGHT_PANEL_WIDTH, 360.0);
        assert_eq!(def.clamped_window_size(), [1040.0, 680.0]);
        assert!((def.ui_zoom - 1.0).abs() < 1e-6);
        assert!(def.enable_scan_cache);
        assert_eq!(def.last_scan_target, None);

        // Simulate loading a v0.1.0 / v0.3.1 settings.json containing legacy `recent_paths` and lacking newer fields
        let legacy_json = r#"{"theme":"Light","group_files":false,"split_fraction":0.62,"recent_paths":["C:\\Users","D:\\Games"]}"#;
        let upgraded: AppSettings = serde_json::from_str::<AppSettings>(legacy_json)
            .expect("legacy json parses")
            .sanitized();
        assert_eq!(upgraded.theme, ThemeMode::Light);
        assert!(!upgraded.group_files);
        assert!(upgraded.explorer_context_menu);
        assert!(upgraded.show_right_panel);
        assert!(!upgraded.always_run_as_admin);
        assert!(upgraded.visible_columns.size);
        assert!(upgraded.visible_columns.modified);
        assert_eq!(upgraded.column_widths, ColumnWidths::default());
        assert_eq!(upgraded.right_panel_width, None);
        assert_eq!(upgraded.right_tab, RightTab::AiAdvisor);
        assert_eq!(upgraded.sort_column, SortColumn::Allocated);
        assert_eq!(upgraded.sort_dir, SortDir::Desc);
        assert_eq!(upgraded.window_size, None);
        assert!((upgraded.ui_zoom - 1.0).abs() < 1e-6);
        assert!(upgraded.enable_scan_cache);
        assert_eq!(upgraded.last_scan_target, None);

        // Full v0.3.0 round-trip + window size & zoom clamping
        let custom = AppSettings {
            column_widths: ColumnWidths {
                size: 112.0,
                modified: 180.0,
                ..ColumnWidths::default()
            },
            right_panel_width: Some(480.0),
            right_tab: RightTab::Extensions,
            sort_column: SortColumn::Files,
            sort_dir: SortDir::Asc,
            window_size: Some([1600.0, 960.0]),
            ui_zoom: 1.30,
            enable_scan_cache: false,
            last_scan_target: Some("all_disks".to_string()),
            ..AppSettings::default()
        };

        let json = serde_json::to_string_pretty(&custom).expect("serialize settings");
        let loaded: AppSettings = serde_json::from_str::<AppSettings>(&json)
            .expect("deserialize settings")
            .sanitized();
        assert_eq!(loaded.column_widths.size, 112.0);
        assert_eq!(loaded.column_widths.modified, 180.0);
        assert_eq!(loaded.right_panel_width, Some(480.0));
        assert_eq!(loaded.right_tab, RightTab::Extensions);
        assert_eq!(loaded.sort_column, SortColumn::Files);
        assert_eq!(loaded.sort_dir, SortDir::Asc);
        assert_eq!(loaded.window_size, Some([1600.0, 960.0]));
        assert_eq!(loaded.clamped_window_size(), [1600.0, 960.0]);
        assert!((loaded.ui_zoom - 1.30).abs() < 1e-6);
        assert!(!loaded.enable_scan_cache);
        assert_eq!(loaded.last_scan_target.as_deref(), Some("all_disks"));

        // Clamping extreme window sizes & UI zoom
        assert_eq!(AppSettings::clamp_ui_zoom(0.10), AppSettings::MIN_UI_ZOOM);
        assert_eq!(AppSettings::clamp_ui_zoom(5.00), AppSettings::MAX_UI_ZOOM);
        assert_eq!(AppSettings::clamp_ui_zoom(f32::NAN), 1.0);
        assert_eq!(
            CacheStatus::UpToDateUsn { elapsed_ms: 3 }
                .badge_label()
                .as_deref(),
            Some("Up to date • USN (3 ms)")
        );
        assert_eq!(
            CacheStatus::SyncedUsn {
                changed_dirs: 2,
                elapsed_ms: 14
            }
            .badge_label()
            .as_deref(),
            Some("Synced 2 folders • USN (14 ms)")
        );

        let tiny = AppSettings {
            window_size: Some([200.0, 100.0]),
            ..AppSettings::default()
        };
        assert_eq!(tiny.clamped_window_size(), AppSettings::MIN_WINDOW_SIZE);
        let huge = AppSettings {
            window_size: Some([9999.0, 9999.0]),
            ..AppSettings::default()
        };
        assert_eq!(huge.clamped_window_size(), AppSettings::MAX_WINDOW_SIZE);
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
        let (f2, d2, b2) = c.step(10_000, 500, 1_000_000_000, 1.0 / 60.0, true);
        assert!(f2 > f1 && f2 < 10_000);
        assert!(d2 > d1 && d2 < 500);
        assert!(b2 > b1 && b2 < 1_000_000_000);

        // Even if raw progress temporarily drops to 0 mid-scan (e.g. MFT->Win32 fallback),
        // monotonic high-water floor guarantees counters NEVER drop backwards!
        let (f3, d3, b3) = c.step(0, 0, 0, 1.0 / 60.0, true);
        assert!(f3 >= f2, "files dropped backwards: {f2} -> {f3}");
        assert!(d3 >= d2, "dirs dropped backwards: {d2} -> {d3}");
        assert!(b3 >= b2, "bytes dropped backwards: {b2} -> {b3}");

        // Even a smaller non-zero dip mid-scan never decreases displayed values
        let (f4, d4, b4) = c.step(100, 5, 50_000, 1.0 / 60.0, true);
        assert!(f4 >= f3, "files dropped backwards: {f3} -> {f4}");
        assert!(d4 >= d3, "dirs dropped backwards: {d3} -> {d4}");
        assert!(b4 >= b3, "bytes dropped backwards: {b3} -> {b4}");

        // Once scanning finishes, settles to exact final targets (even if lower than peak) within 0.25s and stops animating
        let mut last = (0, 0, 0);
        for _ in 0..16 {
            last = c.step(9_800, 490, 950_000_000, 1.0 / 60.0, false);
        }
        assert_eq!(last, (9_800, 490, 950_000_000));
        assert!(!c.is_animating());
    }

    #[test]
    fn zoom_scroll_accumulator_requires_heavy_threshold_and_clamps_cleanly() {
        let mut accum = 0.0_f32;

        // Light precision-touchpad movements below 120.0 threshold must NOT zoom.
        assert_eq!(accumulate_zoom_scroll(&mut accum, 30.0, true), 0);
        assert_eq!(accumulate_zoom_scroll(&mut accum, 45.0, true), 0);
        assert_eq!(accumulate_zoom_scroll(&mut accum, 40.0, true), 0);
        assert!((accum - 115.0).abs() < 1e-4);

        // Crossing 120.0 emits exactly 1 step (+0.04) and retains small remainder (5.0).
        assert_eq!(accumulate_zoom_scroll(&mut accum, 10.0, true), 1);
        assert!((accum - 5.0).abs() < 1e-4);

        // Releasing Ctrl immediately resets leftover accumulator to 0.0.
        assert_eq!(accumulate_zoom_scroll(&mut accum, 0.0, false), 0);
        assert_eq!(accum, 0.0);

        // Standard single mouse wheel notch (120.0 units) emits exactly +1 step (+4%).
        assert_eq!(accumulate_zoom_scroll(&mut accum, 120.0, true), 1);
        let z1 = AppSettings::clamp_ui_zoom(1.0 + AppSettings::UI_ZOOM_WHEEL_STEP);
        assert!((z1 - 1.04).abs() < 1e-6);

        // Reversing scroll direction resets opposite-sign inertia immediately.
        assert_eq!(accumulate_zoom_scroll(&mut accum, 90.0, true), 0);
        assert_eq!(accumulate_zoom_scroll(&mut accum, -60.0, true), 0);
        assert!((accum - (-60.0)).abs() < 1e-4);
        assert_eq!(accumulate_zoom_scroll(&mut accum, -65.0, true), -1);

        // Violent single-frame flick is capped to ±2 steps (±8%) so zoom never teleports.
        accum = 0.0;
        assert_eq!(
            accumulate_zoom_scroll(&mut accum, 900.0, true),
            AppSettings::UI_ZOOM_MAX_WHEEL_STEPS_PER_FRAME
        );
        assert_eq!(
            accumulate_zoom_scroll(&mut accum, -900.0, true),
            -AppSettings::UI_ZOOM_MAX_WHEEL_STEPS_PER_FRAME
        );

        // Key step (5%) and clamping bounds (0.80..=1.50) round cleanly to 2 decimals.
        assert_eq!(AppSettings::MIN_UI_ZOOM, 0.80);
        assert_eq!(AppSettings::MAX_UI_ZOOM, 1.50);
        assert_eq!(AppSettings::UI_ZOOM_KEY_STEP, 0.05);
        assert_eq!(AppSettings::clamp_ui_zoom(0.75), 0.80);
        assert_eq!(AppSettings::clamp_ui_zoom(1.75), 1.50);
        assert_eq!(AppSettings::clamp_ui_zoom(1.0 + 0.05), 1.05);
        assert_eq!(AppSettings::clamp_ui_zoom(1.0400001), 1.04);
    }

    #[test]
    fn session_baseline_diff_calculates_freed_grown_zero_and_file_deltas() {
        use boughbyte::model::FsNode;

        let make_dir = |name: &str| FsNode {
            id: 0,
            parent: None,
            name: name.to_string(),
            is_dir: true,
            size: 0,
            allocated: 0,
            file_count: 0,
            folder_count: 0,
            modified: 0,
            attributes: 0,
            is_reparse: false,
            is_cloud_offline: false,
            is_compressed: false,
            children: Vec::new(),
        };
        let make_file = |name: &str, alloc: u64| FsNode {
            id: 0,
            parent: None,
            name: name.to_string(),
            is_dir: false,
            size: alloc,
            allocated: alloc,
            file_count: 1,
            folder_count: 0,
            modified: 0,
            attributes: 0,
            is_reparse: false,
            is_cloud_offline: false,
            is_compressed: false,
            children: Vec::new(),
        };

        let mut tree = ScanTree::new(
            PathBuf::from(r"C:\Test"),
            ScanStats {
                drive_free_bytes: 100_000_000,
                ..Default::default()
            },
        );
        let downloads = tree.add_node(0, make_dir("Downloads"));
        let iso = tree.add_node(downloads, make_file("ubuntu.iso", 20 * 1024 * 1024));
        let _note = tree.add_node(downloads, make_file("notes.txt", 4096));
        let empty_file = tree.add_node(downloads, make_file("empty.txt", 0));
        tree.recompute_aggregates();

        let baseline = ScanBaseline::capture("test_key".to_string(), &tree);
        assert_eq!(baseline.root_allocated, 20 * 1024 * 1024 + 4096);
        assert_eq!(baseline.root_files, 3);
        assert_eq!(
            baseline.node_allocated.get("downloads"),
            Some(&(20 * 1024 * 1024 + 4096))
        );
        assert_eq!(
            baseline.node_allocated.get("downloads\\ubuntu.iso"),
            Some(&(20 * 1024 * 1024))
        );

        // 1) Zero diff right after capture
        let diff_zero = baseline.diff(&tree);
        assert!(!diff_zero.has_change());
        assert_eq!(diff_zero.delta_allocated, 0);
        assert_eq!(diff_zero.delta_files, 0);
        assert_eq!(diff_zero.pill_label(SizeUnit::Auto), "");

        // 2) Delete 0-byte file -> file-count-only freed pill
        assert!(tree.remove_node_from_tree(empty_file));
        let diff_zero_bytes_file = baseline.diff(&tree);
        assert!(diff_zero_bytes_file.has_change());
        assert!(diff_zero_bytes_file.is_freed());
        assert_eq!(diff_zero_bytes_file.delta_allocated, 0);
        assert_eq!(diff_zero_bytes_file.delta_files, -1);
        assert_eq!(
            diff_zero_bytes_file.pill_label(SizeUnit::Auto),
            "Freed 1 file"
        );

        // 3) Delete 20 MB ISO -> instant Before -> After freed bytes + file delta!
        assert!(tree.remove_node_from_tree(iso));
        let diff_freed = baseline.diff(&tree);
        assert!(diff_freed.has_change());
        assert!(diff_freed.is_freed());
        assert_eq!(diff_freed.delta_allocated, -(20 * 1024 * 1024));
        assert_eq!(diff_freed.delta_files, -2);
        assert_eq!(diff_freed.pill_label(SizeUnit::Auto), "Freed 20.0 MB");
        let tip = diff_freed.tooltip_text(SizeUnit::Auto);
        assert!(tip.contains("Before:"));
        assert!(tip.contains("After:"));
        assert!(tip.contains("Difference: -20.0 MB (-2 files)"));
        assert!(tip.contains("Click to toggle Δ Change column or reset baseline"));

        // 4) Growing bytes (e.g., new 50 MB file added and rescanned against same baseline)
        let _big = tree.add_node(downloads, make_file("new_video.mp4", 50 * 1024 * 1024));
        tree.recompute_aggregates();
        let diff_grown = baseline.diff(&tree);
        assert!(diff_grown.has_change());
        assert!(!diff_grown.is_freed());
        assert_eq!(diff_grown.delta_allocated, 30 * 1024 * 1024);
        assert_eq!(diff_grown.delta_files, -1);
        assert_eq!(diff_grown.pill_label(SizeUnit::Auto), "+30.0 MB");
    }
}
