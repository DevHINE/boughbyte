use crate::model::NodeId;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

/// One top-level item requested for gentle deletion.
#[derive(Debug, Clone)]
pub struct DeleteRequestItem {
    pub node_id: Option<NodeId>,
    pub path: PathBuf,
    pub name: String,
    pub allocated: u64,
}

/// Classification of a delete failure so the UI can render a Windows-style prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeleteErrorKind {
    /// Access denied, read-only, system ACL, or administrator permission required.
    AccessDenied,
    /// File or directory is currently locked / open in another application.
    InUse,
    /// Any other filesystem or shell error.
    Other(String),
}

/// Interactive prompt emitted by the background delete worker when an item needs user input.
#[derive(Debug, Clone)]
pub struct DeletePrompt {
    pub path: PathBuf,
    pub name: String,
    pub size_bytes: u64,
    pub kind: DeleteErrorKind,
    pub detail: String,
    pub is_elevated: bool,
}

/// User choice sent back to the paused background delete worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteDecisionAction {
    /// Grant/unlock permissions (clear read-only, take ownership, or elevate) and delete.
    Allow,
    /// Retry recycling/deleting the item as-is (useful after closing a program holding a lock).
    Retry,
    /// Skip this item and continue deleting remaining items.
    Skip,
    /// Cancel the entire remaining delete operation cleanly.
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeleteDecision {
    pub action: DeleteDecisionAction,
    /// When true, applies `action` automatically to all subsequent matching prompts in this batch.
    pub apply_to_all: bool,
}

/// Live events streamed from the gentle background delete worker to the UI.
#[derive(Debug, Clone)]
pub enum DeleteEvent {
    /// Smooth progress update as each gentle piece is processed.
    Progress {
        completed_units: usize,
        total_units: usize,
        bytes_freed: u64,
        total_bytes: u64,
        current_name: String,
        current_path: PathBuf,
        deleted_files: usize,
        skipped_count: usize,
    },
    /// A top-level requested item (or one of its paths) has been completely removed from disk.
    ItemRemoved {
        node_id: Option<NodeId>,
        path: PathBuf,
        freed_bytes: u64,
    },
    /// Worker paused waiting for user decision on a permission/in-use/error conflict.
    NeedDecision(DeletePrompt),
    /// Worker is waiting for a single silent elevated Windows UAC pass to finish.
    WaitingElevation { count: usize },
    /// Entire delete batch finished (or was cancelled cleanly).
    Finished {
        deleted_items: usize,
        skipped_items: usize,
        freed_bytes: u64,
        cancelled: bool,
    },
}

/// Control handle kept by the UI for an in-flight gentle background deletion.
pub struct DeleteJobHandle {
    pub rx: Receiver<DeleteEvent>,
    pub decision_tx: Sender<DeleteDecision>,
    paused: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
}

impl DeleteJobHandle {
    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Release);
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.paused.store(false, Ordering::Release);
        // Unblock worker if it was waiting on a prompt decision.
        let _ = self.decision_tx.send(DeleteDecision {
            action: DeleteDecisionAction::Cancel,
            apply_to_all: false,
        });
    }

    pub fn send_decision(&self, decision: DeleteDecision) {
        let _ = self.decision_tx.send(decision);
    }
}

/// Thresholds deciding when a folder is decomposed into gentle piece-by-piece units vs recycled directly.
const DIRECT_FOLDER_MAX_CHILDREN: usize = 16;
const DIRECT_FOLDER_MAX_BYTES: u64 = 24 * 1024 * 1024;
/// Gentle inter-item pace (milliseconds) so disk I/O stays calm and never freezes the PC.
const GENTLE_PACE_MS: u64 = 12;
const GENTLE_SMALL_FILE_BATCH: usize = 4;

/// Starts a gentle, low-I/O-priority background deletion job that deletes items piece-by-piece
/// without blocking the UI or saturating the disk.
pub fn start_gentle_delete(items: Vec<DeleteRequestItem>) -> DeleteJobHandle {
    start_gentle_delete_with_pace(items, Duration::from_millis(GENTLE_PACE_MS))
}

pub(crate) fn start_gentle_delete_with_pace(
    items: Vec<DeleteRequestItem>,
    pace: Duration,
) -> DeleteJobHandle {
    let (evt_tx, evt_rx) = mpsc::channel();
    let (dec_tx, dec_rx) = mpsc::channel();
    let paused = Arc::new(AtomicBool::new(false));
    let cancelled = Arc::new(AtomicBool::new(false));

    let paused_bg = Arc::clone(&paused);
    let cancelled_bg = Arc::clone(&cancelled);

    let _ = std::thread::Builder::new()
        .name("boughbyte-gentle-delete".to_string())
        .spawn(move || {
            let _prio_guard = BackgroundIoPriorityGuard::enter();
            run_gentle_delete_worker(items, pace, evt_tx, dec_rx, paused_bg, cancelled_bg);
        });

    DeleteJobHandle {
        rx: evt_rx,
        decision_tx: dec_tx,
        paused,
        cancelled,
    }
}

#[derive(Debug, Clone)]
struct WorkUnit {
    path: PathBuf,
    name: String,
    size_bytes: u64,
    is_dir_cleanup: bool,
    top_index: usize,
}

#[derive(Default)]
struct TopTracker {
    node_id: Option<NodeId>,
    path: PathBuf,
    allocated: u64,
    remaining_units: usize,
    had_skip: bool,
    removed_emitted: bool,
}

#[derive(Default)]
struct AutoDecisions {
    allow_all_access_denied: bool,
    skip_all_access_denied: bool,
    skip_all_in_use: bool,
    allow_all_other: bool,
    skip_all_other: bool,
}

fn wait_if_paused(paused: &AtomicBool, cancelled: &AtomicBool) -> bool {
    while paused.load(Ordering::Acquire) {
        if cancelled.load(Ordering::Acquire) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(35));
    }
    cancelled.load(Ordering::Acquire)
}

fn display_name_for_path(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.to_string_lossy().to_string())
}

fn is_symlink_or_reparse(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        std::fs::symlink_metadata(path)
            .map(|m| {
                m.file_type().is_symlink()
                    || (m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
            })
            .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        std::fs::symlink_metadata(path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
    }
}

/// Expands a directory bottom-up into gentle piece-by-piece units (files first, then emptied
/// subdirectories) without ever following symlinks or NTFS junctions.
fn expand_directory_into_units(
    root: &Path,
    top_index: usize,
    cancelled: &AtomicBool,
    out: &mut Vec<WorkUnit>,
) {
    // Iterative post-order walk: (path, visited_children)
    let mut stack: Vec<(PathBuf, bool)> = vec![(root.to_path_buf(), false)];
    let mut visited_dirs = 0usize;

    while let Some((dir_path, expanded)) = stack.pop() {
        if cancelled.load(Ordering::Acquire) {
            return;
        }
        if expanded {
            out.push(WorkUnit {
                name: display_name_for_path(&dir_path),
                path: dir_path,
                size_bytes: 0,
                is_dir_cleanup: true,
                top_index,
            });
            continue;
        }

        // Never descend into symlinks or NTFS junctions — delete the link itself cleanly.
        if is_symlink_or_reparse(&dir_path) {
            out.push(WorkUnit {
                name: display_name_for_path(&dir_path),
                path: dir_path,
                size_bytes: 0,
                is_dir_cleanup: false,
                top_index,
            });
            continue;
        }

        stack.push((dir_path.clone(), true));

        let Ok(entries) = std::fs::read_dir(&dir_path) else {
            // Unreadable directory (e.g. Access Denied): keep the dir itself as a unit so the
            // user gets a clean Permission prompt for it!
            continue;
        };

        let mut subdirs: Vec<PathBuf> = Vec::new();
        for entry in entries.flatten() {
            if cancelled.load(Ordering::Acquire) {
                return;
            }
            let p = entry.path();
            let meta = std::fs::symlink_metadata(&p).ok();
            let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
            let is_link = is_symlink_or_reparse(&p);
            if is_dir && !is_link {
                subdirs.push(p);
            } else {
                let sz = meta.as_ref().map(|m| m.len()).unwrap_or(0);
                out.push(WorkUnit {
                    name: display_name_for_path(&p),
                    path: p,
                    size_bytes: sz,
                    is_dir_cleanup: false,
                    top_index,
                });
            }
        }

        // Push subdirectories so they are processed gently.
        for sub in subdirs.into_iter().rev() {
            stack.push((sub, false));
        }

        visited_dirs += 1;
        if visited_dirs.is_multiple_of(32) {
            // Yield gently during enumeration of massive folders so disk stays responsive.
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

fn should_decompose_folder(path: &Path, known_allocated: u64) -> bool {
    if is_symlink_or_reparse(path) {
        return false;
    }
    if known_allocated > DIRECT_FOLDER_MAX_BYTES {
        return true;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return false;
    };
    let mut count = 0usize;
    for entry in entries.flatten() {
        count += 1;
        if count > DIRECT_FOLDER_MAX_CHILDREN {
            return true;
        }
        if entry.file_type().is_ok_and(|ft| ft.is_dir()) {
            // Folder has subfolders — decomposing piece-by-piece gives smooth progress and
            // per-file error recovery instead of freezing on a single big Shell call.
            return true;
        }
    }
    false
}

fn run_gentle_delete_worker(
    items: Vec<DeleteRequestItem>,
    pace: Duration,
    tx: Sender<DeleteEvent>,
    decision_rx: Receiver<DeleteDecision>,
    paused: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
) {
    let total_bytes: u64 = items
        .iter()
        .fold(0u64, |acc, it| acc.saturating_add(it.allocated));

    let mut trackers: Vec<TopTracker> = items
        .iter()
        .map(|it| TopTracker {
            node_id: it.node_id,
            path: it.path.clone(),
            allocated: it.allocated,
            remaining_units: 0,
            had_skip: false,
            removed_emitted: false,
        })
        .collect();

    // Build gentle piece-by-piece work queue in the background.
    let mut units: Vec<WorkUnit> = Vec::with_capacity(items.len() * 4);
    for (idx, it) in items.iter().enumerate() {
        if cancelled.load(Ordering::Acquire) {
            break;
        }
        let clean = normalize_path(&it.path);
        let is_dir = clean.is_dir() && !is_symlink_or_reparse(&clean);
        let before_len = units.len();
        if is_dir && should_decompose_folder(&clean, it.allocated) {
            expand_directory_into_units(&clean, idx, &cancelled, &mut units);
        } else {
            units.push(WorkUnit {
                path: clean,
                name: it.name.clone(),
                size_bytes: it.allocated,
                is_dir_cleanup: false,
                top_index: idx,
            });
        }
        trackers[idx].remaining_units = units.len().saturating_sub(before_len);
    }

    if cancelled.load(Ordering::Acquire) {
        let _ = tx.send(DeleteEvent::Finished {
            deleted_items: 0,
            skipped_items: 0,
            freed_bytes: 0,
            cancelled: true,
        });
        return;
    }

    let total_units = units.len().max(1);
    let mut completed_units = 0usize;
    let mut deleted_files = 0usize;
    let mut skipped_count = 0usize;
    let mut bytes_freed = 0u64;
    let mut small_burst = 0usize;
    let mut auto = AutoDecisions::default();
    let mut deferred_elevated: Vec<(PathBuf, usize, u64)> = Vec::new();
    let is_elevated = crate::scanner::shell::is_elevated();

    for unit in units {
        if wait_if_paused(&paused, &cancelled) {
            break;
        }

        let _ = tx.send(DeleteEvent::Progress {
            completed_units,
            total_units,
            bytes_freed,
            total_bytes: total_bytes.max(bytes_freed),
            current_name: unit.name.clone(),
            current_path: unit.path.clone(),
            deleted_files,
            skipped_count,
        });

        let mut unit_succeeded = false;
        let mut unit_skipped = false;

        // If this is an empty-parent cleanup step and a child inside was skipped, don't nag again.
        if unit.is_dir_cleanup && trackers[unit.top_index].had_skip {
            // Try removing quietly if it happens to be empty, otherwise skip silently.
            let _ = try_remove_empty_dir(&unit.path);
            unit_succeeded = !unit.path.exists();
            if !unit_succeeded {
                unit_skipped = true;
            }
        } else {
            loop {
                if wait_if_paused(&paused, &cancelled) {
                    break;
                }

                let attempt = if unit.is_dir_cleanup {
                    delete_emptied_dir_gentle(&unit.path)
                } else {
                    recycle_single_item(&unit.path)
                };

                match attempt {
                    Ok(()) => {
                        unit_succeeded = true;
                        break;
                    }
                    Err(err) => {
                        let kind = classify_delete_error(&err, &unit.path);

                        // Check if "Do this for all" was already selected for this error class.
                        let auto_action = match kind {
                            DeleteErrorKind::AccessDenied if auto.allow_all_access_denied => {
                                Some(DeleteDecisionAction::Allow)
                            }
                            DeleteErrorKind::AccessDenied if auto.skip_all_access_denied => {
                                Some(DeleteDecisionAction::Skip)
                            }
                            DeleteErrorKind::InUse if auto.skip_all_in_use => {
                                Some(DeleteDecisionAction::Skip)
                            }
                            DeleteErrorKind::Other(_) if auto.allow_all_other => {
                                Some(DeleteDecisionAction::Allow)
                            }
                            DeleteErrorKind::Other(_) if auto.skip_all_other => {
                                Some(DeleteDecisionAction::Skip)
                            }
                            _ => None,
                        };

                        let decision = if let Some(act) = auto_action {
                            DeleteDecision {
                                action: act,
                                apply_to_all: true,
                            }
                        } else {
                            let prompt = DeletePrompt {
                                path: unit.path.clone(),
                                name: unit.name.clone(),
                                size_bytes: unit.size_bytes,
                                kind: kind.clone(),
                                detail: err.message.clone(),
                                is_elevated,
                            };
                            if tx.send(DeleteEvent::NeedDecision(prompt)).is_err() {
                                cancelled.store(true, Ordering::Release);
                                break;
                            }
                            match decision_rx.recv() {
                                Ok(d) => {
                                    if d.apply_to_all {
                                        match (&kind, d.action) {
                                            (
                                                DeleteErrorKind::AccessDenied,
                                                DeleteDecisionAction::Allow,
                                            ) => auto.allow_all_access_denied = true,
                                            (
                                                DeleteErrorKind::AccessDenied,
                                                DeleteDecisionAction::Skip,
                                            ) => auto.skip_all_access_denied = true,
                                            (
                                                DeleteErrorKind::InUse,
                                                DeleteDecisionAction::Skip,
                                            ) => auto.skip_all_in_use = true,
                                            (
                                                DeleteErrorKind::Other(_),
                                                DeleteDecisionAction::Allow,
                                            ) => auto.allow_all_other = true,
                                            (
                                                DeleteErrorKind::Other(_),
                                                DeleteDecisionAction::Skip,
                                            ) => auto.skip_all_other = true,
                                            _ => {}
                                        }
                                    }
                                    d
                                }
                                Err(_) => {
                                    cancelled.store(true, Ordering::Release);
                                    break;
                                }
                            }
                        };

                        match decision.action {
                            DeleteDecisionAction::Cancel => {
                                cancelled.store(true, Ordering::Release);
                                break;
                            }
                            DeleteDecisionAction::Skip => {
                                unit_skipped = true;
                                break;
                            }
                            DeleteDecisionAction::Retry => {
                                // Loop immediately to retry.
                                continue;
                            }
                            DeleteDecisionAction::Allow => {
                                // Try local unlock (strip Read-Only/System/Hidden, take ownership if Admin).
                                if force_unlock_and_delete(&unit.path, is_elevated).is_ok() {
                                    unit_succeeded = true;
                                    break;
                                }

                                // If not elevated yet, either queue for ONE single UAC batch (when
                                // "Allow all" is active) or run single silent elevated delete now.
                                if !is_elevated {
                                    if decision.apply_to_all {
                                        deferred_elevated.push((
                                            unit.path.clone(),
                                            unit.top_index,
                                            unit.size_bytes,
                                        ));
                                        // Treat as pending elevated pass; don't mark skipped yet.
                                        break;
                                    } else {
                                        let _ = tx.send(DeleteEvent::WaitingElevation { count: 1 });
                                        if run_elevated_delete_batch(std::slice::from_ref(
                                            &unit.path,
                                        ))
                                        .is_ok()
                                            && !unit.path.exists()
                                        {
                                            unit_succeeded = true;
                                            break;
                                        }
                                    }
                                }

                                // Still couldn't delete even after Allow — if apply_to_all, skip
                                // gracefully instead of infinite-looping; otherwise re-prompt once.
                                if decision.apply_to_all {
                                    unit_skipped = true;
                                    break;
                                }
                                // Let the loop re-attempt/re-prompt so user sees it's still blocked
                                // and can click Skip or Cancel.
                                unit_skipped = true;
                                break;
                            }
                        }
                    }
                }
            }
        }

        if cancelled.load(Ordering::Acquire) {
            break;
        }

        completed_units += 1;
        if unit_succeeded {
            if !unit.is_dir_cleanup {
                deleted_files += 1;
            }
            bytes_freed = bytes_freed.saturating_add(unit.size_bytes);
        } else if unit_skipped {
            skipped_count += 1;
            trackers[unit.top_index].had_skip = true;
        }

        // Update top-level tracker and notify UI immediately when a top-level item finishes!
        let tracker = &mut trackers[unit.top_index];
        tracker.remaining_units = tracker.remaining_units.saturating_sub(1);
        if tracker.remaining_units == 0 && !tracker.removed_emitted && !tracker.path.exists() {
            tracker.removed_emitted = true;
            let _ = tx.send(DeleteEvent::ItemRemoved {
                node_id: tracker.node_id,
                path: tracker.path.clone(),
                freed_bytes: tracker.allocated,
            });
        }

        // Gentle pacing: yield briefly so disk & system stay completely smooth and responsive.
        if !pace.is_zero() {
            if unit.size_bytes >= 512 * 1024 || unit.is_dir_cleanup {
                std::thread::sleep(pace);
                small_burst = 0;
            } else {
                small_burst += 1;
                if small_burst >= GENTLE_SMALL_FILE_BATCH {
                    std::thread::sleep(pace);
                    small_burst = 0;
                }
            }
        }
    }

    // If non-admin user checked "Allow all" for protected items, run ONE single silent UAC pass!
    if !cancelled.load(Ordering::Acquire) && !deferred_elevated.is_empty() {
        let paths: Vec<PathBuf> = deferred_elevated
            .iter()
            .map(|(p, _, _)| p.clone())
            .collect();
        let _ = tx.send(DeleteEvent::WaitingElevation { count: paths.len() });
        let _ = run_elevated_delete_batch(&paths);
        for (p, top_idx, sz) in deferred_elevated {
            if !p.exists() {
                deleted_files += 1;
                bytes_freed = bytes_freed.saturating_add(sz);
                let tracker = &mut trackers[top_idx];
                if !tracker.removed_emitted && !tracker.path.exists() {
                    tracker.removed_emitted = true;
                    let _ = tx.send(DeleteEvent::ItemRemoved {
                        node_id: tracker.node_id,
                        path: tracker.path.clone(),
                        freed_bytes: tracker.allocated,
                    });
                }
            } else {
                skipped_count += 1;
            }
        }
    }

    // Final catch-up check for any top-level items removed on disk.
    let mut removed_top_count = 0usize;
    for tracker in &mut trackers {
        if tracker.removed_emitted {
            removed_top_count += 1;
        } else if !tracker.path.exists() {
            tracker.removed_emitted = true;
            removed_top_count += 1;
            let _ = tx.send(DeleteEvent::ItemRemoved {
                node_id: tracker.node_id,
                path: tracker.path.clone(),
                freed_bytes: tracker.allocated,
            });
        }
    }

    let _ = tx.send(DeleteEvent::Progress {
        completed_units: total_units,
        total_units,
        bytes_freed,
        total_bytes: total_bytes.max(bytes_freed),
        current_name: String::new(),
        current_path: PathBuf::new(),
        deleted_files,
        skipped_count,
    });

    let _ = tx.send(DeleteEvent::Finished {
        deleted_items: removed_top_count.max(deleted_files),
        skipped_items: skipped_count,
        freed_bytes: bytes_freed,
        cancelled: cancelled.load(Ordering::Acquire),
    });
}

#[derive(Debug)]
struct RawDeleteError {
    code: i32,
    message: String,
}

fn classify_delete_error(err: &RawDeleteError, path: &Path) -> DeleteErrorKind {
    match err.code {
        5 | 120 | 1314 => DeleteErrorKind::AccessDenied,
        32 | 33 | 145 => DeleteErrorKind::InUse,
        _ => {
            // Probe read-only attribute or OS permission error to classify accurately.
            if let Ok(meta) = std::fs::symlink_metadata(path)
                && meta.permissions().readonly()
            {
                return DeleteErrorKind::AccessDenied;
            }
            if let Err(io_err) = std::fs::OpenOptions::new().write(true).open(path) {
                match io_err.raw_os_error() {
                    Some(5) => return DeleteErrorKind::AccessDenied,
                    Some(32) | Some(33) => return DeleteErrorKind::InUse,
                    _ => {}
                }
            }
            DeleteErrorKind::Other(err.message.clone())
        }
    }
}

fn try_remove_empty_dir(path: &Path) -> Result<(), std::io::Error> {
    if !path.exists() {
        return Ok(());
    }
    std::fs::remove_dir(path)
}

fn delete_emptied_dir_gentle(path: &Path) -> Result<(), RawDeleteError> {
    if !path.exists() {
        return Ok(());
    }
    match std::fs::remove_dir(path) {
        Ok(()) => Ok(()),
        Err(_) => recycle_single_item(path),
    }
}

/// Executes the silent elevated delete list CLI mode (`boughbyte.exe --elevated-delete-list <file>`).
/// Called with no GUI window (`windows_subsystem = "windows"`), processes each path gently with
/// full Admin privileges + attribute/ACL unlock, and removes the temporary list file afterwards.
pub fn run_elevated_delete_list_file(list_file: &Path) -> Result<(), String> {
    let content = std::fs::read_to_string(list_file)
        .map_err(|e| format!("Failed to read elevated delete list: {e}"))?;
    let _ = std::fs::remove_file(list_file);

    #[cfg(windows)]
    imp::enable_admin_delete_privileges();

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let p = PathBuf::from(trimmed);
        if !p.exists() {
            continue;
        }
        if recycle_single_item(&p).is_err() {
            let _ = force_unlock_and_delete(&p, true);
        }
    }
    Ok(())
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE, HWND, LUID};
    use windows::Win32::Security::{
        AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
        TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
    };
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY,
        FILE_ATTRIBUTE_SYSTEM, GetFileAttributesW, INVALID_FILE_ATTRIBUTES, SetFileAttributesW,
    };
    use windows::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentThread, INFINITE, OpenProcessToken, SetThreadPriority,
        THREAD_MODE_BACKGROUND_BEGIN, THREAD_MODE_BACKGROUND_END, THREAD_PRIORITY_BELOW_NORMAL,
        WaitForSingleObject,
    };
    use windows::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
        SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, SHFILEOPSTRUCTW, SHFileOperationW,
        ShellExecuteExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    use windows::core::{PCWSTR, w};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    pub struct BackgroundIoPriorityGuard {
        entered_bg_mode: bool,
    }

    impl BackgroundIoPriorityGuard {
        pub fn enter() -> Self {
            unsafe {
                let thread = GetCurrentThread();
                let entered = SetThreadPriority(thread, THREAD_MODE_BACKGROUND_BEGIN).is_ok();
                if !entered {
                    let _ = SetThreadPriority(thread, THREAD_PRIORITY_BELOW_NORMAL);
                }
                Self {
                    entered_bg_mode: entered,
                }
            }
        }
    }

    impl Drop for BackgroundIoPriorityGuard {
        fn drop(&mut self) {
            if self.entered_bg_mode {
                unsafe {
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END);
                }
            }
        }
    }

    fn to_wide_null(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn to_wide_double_null(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain([0, 0]).collect()
    }

    pub fn normalize_path(path: &Path) -> PathBuf {
        let normalized = crate::scanner::context_menu::normalize_shell_path(path);
        let s = normalized.to_string_lossy();
        let trimmed = if s.len() > 3 {
            s.trim_end_matches('\\')
        } else {
            s.as_ref()
        };
        let abs = if Path::new(trimmed).is_absolute() {
            PathBuf::from(trimmed)
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(trimmed))
                .unwrap_or_else(|_| PathBuf::from(trimmed))
        };
        crate::scanner::context_menu::normalize_shell_path(&abs)
    }

    fn is_drive_root(path: &Path) -> bool {
        let s = path.to_string_lossy();
        s.len() <= 3 && s.as_bytes().get(1) == Some(&b':')
    }

    pub fn recycle_single_item(path: &Path) -> Result<(), RawDeleteError> {
        let clean = normalize_path(path);
        if !clean.exists() && std::fs::symlink_metadata(&clean).is_err() {
            return Ok(());
        }
        if is_drive_root(&clean) {
            return Err(RawDeleteError {
                code: 5,
                message: "Cannot delete a drive root.".to_string(),
            });
        }

        let wide = to_wide_double_null(clean.as_os_str());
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
            let eff_code = if code == 0 { 1223 } else { code };
            let message = match eff_code {
                5 | 120 => "Access denied — permission required to delete this item.".to_string(),
                32 | 33 => "This item is currently open in another program.".to_string(),
                124 => "Windows could not recycle this path directly (path too long or protected)."
                    .to_string(),
                _ => format!("Windows could not delete this item (error {eff_code})."),
            };
            Err(RawDeleteError {
                code: eff_code,
                message,
            })
        }
    }

    fn clear_restrictive_attributes(path: &Path) {
        let wide = to_wide_null(path.as_os_str());
        let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
        if attrs == INVALID_FILE_ATTRIBUTES {
            return;
        }
        let restrictive =
            FILE_ATTRIBUTE_READONLY.0 | FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0;
        if attrs & restrictive != 0 {
            let cleared = attrs & !restrictive;
            let next = if cleared == 0 {
                FILE_ATTRIBUTE_NORMAL.0
            } else {
                cleared
            };
            let _ = unsafe {
                SetFileAttributesW(
                    PCWSTR(wide.as_ptr()),
                    windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(next),
                )
            };
        }
    }

    fn clear_attributes_recursive(path: &Path) {
        clear_restrictive_attributes(path);
        if path.is_dir() && !is_symlink_or_reparse(path) {
            let mut stack = vec![path.to_path_buf()];
            while let Some(dir) = stack.pop() {
                if let Ok(entries) = std::fs::read_dir(&dir) {
                    for entry in entries.flatten() {
                        let p = entry.path();
                        clear_restrictive_attributes(&p);
                        if p.is_dir() && !is_symlink_or_reparse(&p) {
                            stack.push(p);
                        }
                    }
                }
            }
        }
    }

    pub fn enable_admin_delete_privileges() {
        unsafe {
            let mut token = HANDLE::default();
            if OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
                &mut token,
            )
            .is_err()
            {
                return;
            }
            for priv_name in [
                w!("SeTakeOwnershipPrivilege"),
                w!("SeRestorePrivilege"),
                w!("SeBackupPrivilege"),
            ] {
                let mut luid = LUID::default();
                if LookupPrivilegeValueW(PCWSTR::null(), priv_name, &mut luid).is_ok() {
                    let tp = TOKEN_PRIVILEGES {
                        PrivilegeCount: 1,
                        Privileges: [LUID_AND_ATTRIBUTES {
                            Luid: luid,
                            Attributes: SE_PRIVILEGE_ENABLED,
                        }],
                    };
                    let _ = AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None);
                }
            }
            let _ = CloseHandle(token);
        }
    }

    fn take_ownership_and_grant_admin_silent(path: &Path) {
        enable_admin_delete_privileges();
        let path_str = path.to_string_lossy().to_string();
        let is_dir = path.is_dir() && !is_symlink_or_reparse(path);

        // Silent zero-window `takeown` + `icacls` grant Builtin\Administrators (*S-1-5-32-544) Full Control.
        let mut takeown = Command::new("takeown.exe");
        takeown.arg("/F").arg(&path_str).arg("/A");
        if is_dir {
            takeown.arg("/R").arg("/D").arg("Y");
        }
        let _ = takeown
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();

        let mut icacls = Command::new("icacls.exe");
        icacls
            .arg(&path_str)
            .arg("/grant")
            .arg("*S-1-5-32-544:F")
            .arg("/C")
            .arg("/Q");
        if is_dir {
            icacls.arg("/T");
        }
        let _ = icacls
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }

    pub fn force_unlock_and_delete(path: &Path, is_elevated: bool) -> Result<(), RawDeleteError> {
        let clean = normalize_path(path);
        if !clean.exists() && std::fs::symlink_metadata(&clean).is_err() {
            return Ok(());
        }
        if is_drive_root(&clean) {
            return Err(RawDeleteError {
                code: 5,
                message: "Cannot delete a drive root.".to_string(),
            });
        }

        // Step 1: Clear Read-Only / Hidden / System attributes and retry Recycle Bin.
        clear_attributes_recursive(&clean);
        if recycle_single_item(&clean).is_ok() {
            return Ok(());
        }

        // Step 2: If already Admin, take ownership & grant Administrators Full Control silently.
        if is_elevated {
            take_ownership_and_grant_admin_silent(&clean);
            clear_attributes_recursive(&clean);
            if recycle_single_item(&clean).is_ok() {
                return Ok(());
            }
        }

        // Step 3: Direct filesystem removal fallback (handles >260 char paths or Recycle Bin quirks).
        let direct_res = if clean.is_dir() && !is_symlink_or_reparse(&clean) {
            std::fs::remove_dir_all(&clean)
        } else {
            std::fs::remove_file(&clean)
        };

        match direct_res {
            Ok(()) => Ok(()),
            Err(e) => Err(RawDeleteError {
                code: e.raw_os_error().unwrap_or(5),
                message: format!("Could not remove item: {e}"),
            }),
        }
    }

    pub fn run_elevated_delete_batch(paths: &[PathBuf]) -> Result<(), String> {
        if paths.is_empty() {
            return Ok(());
        }
        let exe =
            std::env::current_exe().map_err(|e| format!("Failed to locate executable: {e}"))?;

        let temp_file = std::env::temp_dir().join(format!(
            "boughbyte_elev_del_{}_{}.txt",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0)
        ));
        let mut body = String::new();
        for p in paths {
            body.push_str(&p.to_string_lossy());
            body.push('\n');
        }
        std::fs::write(&temp_file, body)
            .map_err(|e| format!("Failed to prepare elevated delete list: {e}"))?;

        let exe_wide = to_wide_null(exe.as_os_str());
        let params_str = format!(
            "--elevated-delete-list {}",
            crate::scanner::shell::quote_windows_arg(&temp_file.to_string_lossy())
        );
        let params_wide = to_wide_null(OsStr::new(&params_str));

        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS,
            hwnd: HWND::default(),
            lpVerb: w!("runas"),
            lpFile: PCWSTR(exe_wide.as_ptr()),
            lpParameters: PCWSTR(params_wide.as_ptr()),
            nShow: SW_HIDE.0,
            ..Default::default()
        };

        match unsafe { ShellExecuteExW(&mut sei) } {
            Ok(()) => {
                if !sei.hProcess.is_invalid() {
                    unsafe {
                        let _ = WaitForSingleObject(sei.hProcess, INFINITE);
                        let _ = CloseHandle(sei.hProcess);
                    }
                }
                let _ = std::fs::remove_file(&temp_file);
                Ok(())
            }
            Err(err) => {
                let _ = std::fs::remove_file(&temp_file);
                if err.code() == ERROR_CANCELLED.to_hresult() {
                    Err("Administrator permission was cancelled.".to_string())
                } else {
                    Err(format!("Failed to request Administrator permission: {err}"))
                }
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub struct BackgroundIoPriorityGuard;
    impl BackgroundIoPriorityGuard {
        pub fn enter() -> Self {
            Self
        }
    }

    pub fn normalize_path(path: &Path) -> PathBuf {
        path.to_path_buf()
    }

    pub fn recycle_single_item(path: &Path) -> Result<(), RawDeleteError> {
        if !path.exists() {
            return Ok(());
        }
        let res = if path.is_dir() && !is_symlink_or_reparse(path) {
            std::fs::remove_dir_all(path)
        } else {
            std::fs::remove_file(path)
        };
        res.map_err(|e| RawDeleteError {
            code: e.raw_os_error().unwrap_or(5),
            message: e.to_string(),
        })
    }

    pub fn force_unlock_and_delete(path: &Path, _is_elevated: bool) -> Result<(), RawDeleteError> {
        if let Ok(meta) = std::fs::metadata(path) {
            let mut perms = meta.permissions();
            perms.set_readonly(false);
            let _ = std::fs::set_permissions(path, perms);
        }
        recycle_single_item(path)
    }

    pub fn run_elevated_delete_batch(_paths: &[PathBuf]) -> Result<(), String> {
        Err("Elevated delete is only supported on Windows.".to_string())
    }
}

use imp::{
    BackgroundIoPriorityGuard, force_unlock_and_delete, normalize_path, recycle_single_item,
    run_elevated_delete_batch,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn gentle_delete_removes_nested_folder_piece_by_piece_with_progress() {
        let dir = tempdir().expect("tempdir");
        let target = dir.path().join("big_cache");
        fs::create_dir_all(target.join("sub_a")).unwrap();
        fs::create_dir_all(target.join("sub_b")).unwrap();
        fs::write(target.join("sub_a/f1.bin"), vec![1u8; 4096]).unwrap();
        fs::write(target.join("sub_a/f2.bin"), vec![2u8; 8192]).unwrap();
        fs::write(target.join("sub_b/f3.bin"), vec![3u8; 2048]).unwrap();

        let handle = start_gentle_delete_with_pace(
            vec![DeleteRequestItem {
                node_id: Some(7),
                path: target.clone(),
                name: "big_cache".to_string(),
                allocated: 4096 + 8192 + 2048,
            }],
            Duration::ZERO,
        );

        let mut progress_events = 0usize;
        let mut item_removed = false;
        let mut finished_ok = false;

        while let Ok(evt) = handle.rx.recv() {
            match evt {
                DeleteEvent::Progress { .. } => progress_events += 1,
                DeleteEvent::ItemRemoved { node_id, path, .. } => {
                    assert_eq!(node_id, Some(7));
                    assert_eq!(path, target);
                    item_removed = true;
                }
                DeleteEvent::NeedDecision(_) => {
                    handle.send_decision(DeleteDecision {
                        action: DeleteDecisionAction::Allow,
                        apply_to_all: true,
                    });
                }
                DeleteEvent::WaitingElevation { .. } => {}
                DeleteEvent::Finished {
                    deleted_items,
                    skipped_items,
                    cancelled,
                    ..
                } => {
                    assert!(!cancelled);
                    assert_eq!(skipped_items, 0);
                    assert!(deleted_items >= 1);
                    finished_ok = true;
                    break;
                }
            }
        }

        assert!(finished_ok, "expected Finished event");
        assert!(item_removed, "expected ItemRemoved event");
        assert!(
            progress_events >= 3,
            "expected piece-by-piece progress updates"
        );
        assert!(!target.exists(), "target folder should be removed");
    }

    #[test]
    fn gentle_delete_handles_readonly_file_unlock_cleanly() {
        let dir = tempdir().expect("tempdir");
        let ro_file = dir.path().join("readonly_item.dat");
        fs::write(&ro_file, vec![9u8; 1024]).unwrap();
        let mut perms = fs::metadata(&ro_file).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&ro_file, perms).unwrap();

        let handle = start_gentle_delete_with_pace(
            vec![DeleteRequestItem {
                node_id: Some(3),
                path: ro_file.clone(),
                name: "readonly_item.dat".to_string(),
                allocated: 1024,
            }],
            Duration::ZERO,
        );

        while let Ok(evt) = handle.rx.recv() {
            match evt {
                DeleteEvent::NeedDecision(_) => {
                    handle.send_decision(DeleteDecision {
                        action: DeleteDecisionAction::Allow,
                        apply_to_all: false,
                    });
                }
                DeleteEvent::Finished {
                    cancelled,
                    skipped_items,
                    ..
                } => {
                    assert!(!cancelled);
                    assert_eq!(skipped_items, 0);
                    break;
                }
                _ => {}
            }
        }

        assert!(!ro_file.exists(), "read-only file should be deleted");
    }

    #[test]
    fn gentle_delete_can_be_cancelled_cleanly() {
        let dir = tempdir().expect("tempdir");
        let mut reqs = Vec::new();
        for i in 0..8 {
            let p = dir.path().join(format!("item_{i}.tmp"));
            fs::write(&p, b"data").unwrap();
            reqs.push(DeleteRequestItem {
                node_id: Some(i),
                path: p,
                name: format!("item_{i}.tmp"),
                allocated: 4,
            });
        }

        let handle = start_gentle_delete_with_pace(reqs, Duration::from_millis(25));
        handle.cancel();

        let mut saw_cancelled = false;
        while let Ok(evt) = handle.rx.recv() {
            if let DeleteEvent::Finished { cancelled, .. } = evt {
                saw_cancelled = cancelled;
                break;
            }
        }
        assert!(saw_cancelled);
    }
}
