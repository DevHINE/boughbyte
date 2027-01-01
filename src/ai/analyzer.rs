use crate::ai::{
    AuditFinding, FindingCategory, FindingSource, PathPrivacyMap, SafetyLevel, SmartAuditReport,
};
use crate::model::{NodeId, ScanTree, SizeUnit, format_bytes, format_count};
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

const MIN_FINDING_BYTES: u64 = 10 * 1024 * 1024; // 10 MB minimum for automatic clutter cards
const MIN_UNUSED_ITEM_BYTES: u64 = 150 * 1024 * 1024; // 150 MB for dormant/unused highlights
const MIN_ORPHAN_APPDATA_BYTES: u64 = 80 * 1024 * 1024; // 80 MB for uninstalled app leftovers
const MIN_GAME_BYTES: u64 = 500 * 1024 * 1024; // 500 MB for installed/unused game cards

#[derive(Debug, Clone)]
pub struct InstalledAppInfo {
    pub display_name: String,
    pub publisher: String,
    pub install_location: String,
}

/// Reads Windows Registry Uninstall keys (`HKLM`, `HKLM\WOW6432Node`, `HKCU`) in < 20ms
/// to build a real-time inventory of currently installed Windows apps and games.
/// Used to detect orphaned leftovers of uninstalled apps and cross-link app components!
pub fn enumerate_installed_apps() -> Vec<InstalledAppInfo> {
    #[cfg(windows)]
    {
        imp_reg::enumerate_installed_apps_win()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

#[cfg(windows)]
mod imp_reg {
    use super::InstalledAppInfo;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ, REG_VALUE_TYPE, RegCloseKey,
        RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW,
    };
    use windows::core::{PCWSTR, PWSTR};

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn read_reg_sz(hkey: HKEY, name: &str) -> Option<String> {
        let wname = to_wide(name);
        let mut rtype = REG_VALUE_TYPE(0);
        let mut size = 0u32;
        let ok = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(wname.as_ptr()),
                None,
                Some(&mut rtype),
                None,
                Some(&mut size),
            )
        };
        if ok.is_err() || rtype != REG_SZ || !(2..=4096).contains(&size) {
            return None;
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2)];
        let ok2 = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(wname.as_ptr()),
                None,
                Some(&mut rtype),
                Some(buf.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        if ok2.is_err() {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let s = String::from_utf16_lossy(&buf[..end]).trim().to_string();
        if s.is_empty() { None } else { Some(s) }
    }

    pub fn enumerate_installed_apps_win() -> Vec<InstalledAppInfo> {
        let roots: &[(HKEY, &str)] = &[
            (
                HKEY_LOCAL_MACHINE,
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
            ),
            (
                HKEY_LOCAL_MACHINE,
                r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
            ),
            (
                HKEY_CURRENT_USER,
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
            ),
        ];

        let mut out = Vec::with_capacity(256);
        let mut seen = std::collections::HashSet::new();

        for &(root, subkey) in roots {
            let wsub = to_wide(subkey);
            let mut parent = HKEY::default();
            if unsafe { RegOpenKeyExW(root, PCWSTR(wsub.as_ptr()), 0, KEY_READ, &mut parent) }
                .is_err()
            {
                continue;
            }
            let mut idx = 0u32;
            let mut name_buf = [0u16; 260];
            loop {
                let mut name_len = name_buf.len() as u32;
                let res = unsafe {
                    RegEnumKeyExW(
                        parent,
                        idx,
                        PWSTR(name_buf.as_mut_ptr()),
                        &mut name_len,
                        None,
                        PWSTR::null(),
                        None,
                        None,
                    )
                };
                if res.is_err() {
                    break;
                }
                idx += 1;
                if idx > 4000 {
                    break;
                }
                let child_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
                let wchild = to_wide(&child_name);
                let mut child = HKEY::default();
                if unsafe {
                    RegOpenKeyExW(parent, PCWSTR(wchild.as_ptr()), 0, KEY_READ, &mut child)
                }
                .is_err()
                {
                    continue;
                }
                if let Some(display_name) = read_reg_sz(child, "DisplayName") {
                    let key_lower = display_name.to_ascii_lowercase();
                    if seen.insert(key_lower) {
                        out.push(InstalledAppInfo {
                            display_name,
                            publisher: read_reg_sz(child, "Publisher").unwrap_or_default(),
                            install_location: read_reg_sz(child, "InstallLocation")
                                .unwrap_or_default(),
                        });
                    }
                }
                let _ = unsafe { RegCloseKey(child) };
            }
            let _ = unsafe { RegCloseKey(parent) };
        }
        out
    }
}

/// Fast normalized lookup index over Windows installed applications & publishers.
#[derive(Debug, Default)]
pub struct InstalledAppsIndex {
    pub apps: Vec<InstalledAppInfo>,
    tokens: HashSet<String>,
    install_paths_lower: Vec<String>,
}

impl InstalledAppsIndex {
    pub fn from_apps(apps: Vec<InstalledAppInfo>) -> Self {
        let mut tokens = HashSet::with_capacity(apps.len() * 3);
        let mut install_paths_lower = Vec::with_capacity(apps.len());
        for app in &apps {
            for tok in extract_name_tokens(&app.display_name) {
                tokens.insert(tok);
            }
            for tok in extract_name_tokens(&app.publisher) {
                tokens.insert(tok);
            }
            let loc = normalize_win_path_lower(&app.install_location);
            if !loc.is_empty() {
                if let Some(leaf) = loc.rsplit('\\').next()
                    && leaf.len() >= 3
                {
                    tokens.insert(leaf.to_string());
                }
                install_paths_lower.push(loc);
            }
        }
        Self {
            apps,
            tokens,
            install_paths_lower,
        }
    }

    pub fn collect_system() -> Self {
        Self::from_apps(enumerate_installed_apps())
    }

    pub fn matches_folder_or_vendor(&self, folder_name: &str, full_norm_path: &str) -> bool {
        if self.apps.is_empty() {
            return true; // If registry unavailable (e.g. non-Windows), never falsely claim orphan!
        }
        let lower_name = folder_name.to_ascii_lowercase();
        if is_always_known_system_or_runtime_vendor(&lower_name) {
            return true;
        }
        if self
            .install_paths_lower
            .iter()
            .any(|p| full_norm_path.starts_with(p) || p.starts_with(full_norm_path))
        {
            return true;
        }
        for tok in extract_name_tokens(&lower_name) {
            if self.tokens.contains(&tok) {
                return true;
            }
        }
        false
    }
}

fn extract_name_tokens(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let lower = s.to_ascii_lowercase();
    let compact: String = lower
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    if compact.len() >= 4 {
        out.push(compact);
    }
    for part in lower.split(|c: char| !c.is_ascii_alphanumeric()) {
        if part.len() >= 4
            && !matches!(
                part,
                "inc"
                    | "corp"
                    | "corporation"
                    | "software"
                    | "technologies"
                    | "studio"
                    | "studios"
                    | "games"
                    | "game"
                    | "app"
                    | "apps"
                    | "client"
                    | "desktop"
                    | "windows"
                    | "microsoft"
                    | "update"
                    | "updater"
                    | "runtime"
                    | "helper"
                    | "service"
                    | "data"
                    | "cache"
                    | "local"
                    | "roaming"
                    | "temp"
                    | "common"
                    | "files"
                    | "program"
                    | "version"
                    | "x64"
                    | "x86"
                    | "win64"
                    | "win32"
            )
        {
            out.push(part.to_string());
        }
    }
    out
}

fn is_always_known_system_or_runtime_vendor(lower: &str) -> bool {
    matches!(
        lower,
        "microsoft"
            | "windows"
            | "packages"
            | "programs"
            | "temp"
            | "crashdumps"
            | "d3dscache"
            | "fontcache"
            | "iconcache"
            | "connecteddevicesplatform"
            | "comms"
            | "squirreltemp"
            | "elevateddiagnostics"
            | "peerdistrepub"
            | "publishers"
            | "assembly"
            | "google"
            | "mozilla"
            | "chromium"
            | "braveSoftware"
            | "bravesoftware"
            | "opera software"
            | "nvidia"
            | "nvidia corporation"
            | "amd"
            | "intel"
            | "realtek"
            | "steam"
            | "valve"
            | "epicgameslauncher"
            | "riot games"
            | "battle.net"
            | "blizzard entertainment"
            | "electronic arts"
            | "ubisoft"
            | "discord"
            | "spotify"
            | "telegram desktop"
            | "whatsapp"
            | "slack"
            | "zoom"
            | "code"
            | "vscode"
            | "jetbrains"
            | "github"
            | "docker"
            | "ollama"
            | "pip"
            | "npm-cache"
            | "yarn"
            | "pnpm"
            | "nuget"
            | "uv"
            | "cargo"
            | "rustup"
            | "boughbyte"
            | "apple"
            | "apple computer"
            | "adobe"
            | "identities"
            | "speech"
            | "tiles"
            | "cef"
            | "electron"
            | "gtk-2.0"
            | "gtk-3.0"
            | "python"
            | "node-gyp"
            | "cache"
            | "crashpad"
            | "ms-playwright"
            | "torch"
            | "huggingface"
            | "t3"
    )
}

/// Hard-coded Safety Guardrail: returns a warning reason if `path` is a critical Windows / OS /
/// active driver / root directory that MUST NEVER be marked as safe to manually delete, even if
/// an external AI model suggests it.
pub fn protected_system_reason(path: &Path) -> Option<&'static str> {
    let raw = path.to_string_lossy();
    let norm = normalize_win_path_lower(&raw);
    if norm.is_empty() || norm == "this pc" {
        return Some("Virtual or root system container cannot be deleted.");
    }

    if norm.len() <= 3 && norm.as_bytes().get(1) == Some(&b':') {
        return Some("Drive root cannot be deleted.");
    }

    let without_drive = strip_drive_prefix(&norm);
    let trimmed = without_drive.trim_matches('\\');

    if matches!(
        trimmed,
        "windows"
            | "windows\\system32"
            | "windows\\syswow64"
            | "windows\\winsxs"
            | "windows\\boot"
            | "windows\\servicing"
            | "windows\\installer"
            | "windows\\assembly"
            | "windows\\system32\\drivers"
            | "windows\\system32\\driverstore"
            | "windows\\system32\\driverstore\\filerepository"
            | "windows\\system32\\config"
            | "program files"
            | "program files (x86)"
            | "programdata"
            | "users"
            | "recovery"
            | "efi"
            | "boot"
            | "system volume information"
            | "pagefile.sys"
            | "hiberfil.sys"
            | "swapfile.sys"
            | "bootmgr"
            | "bootnxt"
    ) {
        return Some(
            "Critical Windows OS, active driver store, or root system folder — do NOT delete manually.",
        );
    }

    if trimmed.starts_with("windows\\system32\\")
        || trimmed.starts_with("windows\\syswow64\\")
        || trimmed.starts_with("windows\\winsxs\\")
        || trimmed.starts_with("windows\\boot\\")
        || trimmed.starts_with("windows\\servicing\\")
        || trimmed.starts_with("windows\\installer\\")
        || trimmed.starts_with("system volume information\\")
        || trimmed.starts_with("recovery\\")
    {
        return Some(
            "Protected Windows system/driver path — use official Windows tools (Disk Cleanup / pnputil / DISM) instead of deleting manually.",
        );
    }

    if let Some(after_users) = trimmed.strip_prefix("users\\") {
        let segs: Vec<&str> = after_users.split('\\').filter(|s| !s.is_empty()).collect();
        if segs.len() <= 1 {
            return Some("Windows user profile root directory cannot be deleted.");
        }
        if segs.len() == 2
            && matches!(
                segs[1],
                "appdata"
                    | "desktop"
                    | "documents"
                    | "downloads"
                    | "pictures"
                    | "videos"
                    | "music"
                    | "saved games"
            )
        {
            return Some(
                "Primary user library/AppData root — inspect files inside instead of deleting the whole folder.",
            );
        }
        if segs.len() == 3
            && segs[1] == "appdata"
            && matches!(segs[2], "local" | "roaming" | "locallow")
        {
            return Some(
                "AppData root contains settings for all installed apps — inspect individual subfolders instead.",
            );
        }
    }

    None
}

/// Enforces the hard-coded safety guardrail on any finding (local OR returned by an AI model).
pub fn apply_safety_guardrail(finding: &mut AuditFinding) {
    if let Some(reason) = protected_system_reason(&finding.path) {
        finding.safety = SafetyLevel::DoNotDelete;
        finding.selected_for_clean = false;
        if finding.category == FindingCategory::Other {
            finding.category = FindingCategory::SystemProtected;
        }
        if !finding.reason.contains("Safety Shield") {
            finding.reason = format!("{} [Safety Shield: {}]", finding.reason, reason);
        }
    }
}

/// Builds a fast index of key vendor/app/game directories across `Program Files`, `ProgramData`,
/// `AppData`, `Saved Games`, `Documents`, and `SteamLibrary` so any folder/file can instantly
/// discover **linked / related items** elsewhere on disk!
struct EcosystemLinkIndex {
    /// lowercase token -> Vec<(PathBuf, u64)>
    by_token: HashMap<String, Vec<(PathBuf, u64)>>,
}

impl EcosystemLinkIndex {
    fn build(tree: &ScanTree) -> Self {
        let mut by_token: HashMap<String, Vec<(PathBuf, u64)>> = HashMap::with_capacity(256);
        let mut stack: Vec<(NodeId, PathBuf, usize)> = vec![(tree.root, tree.root_path.clone(), 0)];

        while let Some((id, path, depth)) = stack.pop() {
            let Some(node) = tree.get(id) else {
                continue;
            };
            if node.parent.is_none() && id != tree.root {
                continue;
            }
            if !node.is_dir {
                continue;
            }
            let alloc = node.allocated.max(node.size);
            if id != tree.root && alloc < 1_048_576 {
                continue;
            }

            let norm = normalize_win_path_lower(&path.to_string_lossy());
            let rel = strip_drive_prefix(&norm).trim_matches('\\');

            // Index meaningful app/game/vendor level folders
            let is_linkable_level = (2..=6).contains(&depth)
                && (rel.starts_with("program files\\")
                    || rel.starts_with("program files (x86)\\")
                    || rel.starts_with("programdata\\")
                    || rel.contains("\\appdata\\local\\")
                    || rel.contains("\\appdata\\roaming\\")
                    || rel.contains("\\appdata\\locallow\\")
                    || rel.contains("\\saved games\\")
                    || rel.contains("\\documents\\my games\\")
                    || rel.contains("\\steamapps\\common\\")
                    || rel.contains("\\epic games\\")
                    || rel.contains("\\riot games\\")
                    || rel.contains("\\xboxgames\\"));

            if is_linkable_level {
                let seg_count = rel.split('\\').count();
                let is_direct_entity = seg_count <= 5 || rel.contains("\\steamapps\\common\\");
                if is_direct_entity {
                    for tok in extract_name_tokens(&node.name) {
                        if tok.len() >= 4 {
                            let entry = by_token.entry(tok).or_default();
                            if entry.len() < 12 {
                                entry.push((path.clone(), alloc));
                            }
                        }
                    }
                }
            }

            if depth < 6 {
                for &cid in &node.children {
                    let Some(child) = tree.get(cid) else {
                        continue;
                    };
                    if !child.is_dir {
                        continue;
                    }
                    let child_path = if tree.is_virtual_root {
                        if let Some(mp) = tree.virtual_mount_path(cid) {
                            mp.to_path_buf()
                        } else {
                            path.join(&child.name)
                        }
                    } else {
                        path.join(&child.name)
                    };
                    stack.push((cid, child_path, depth + 1));
                }
            }
        }

        Self { by_token }
    }

    fn related_for(&self, path: &Path, entity_name: &str) -> Vec<String> {
        let self_norm = normalize_win_path_lower(&path.to_string_lossy());
        let mut found: Vec<(String, u64)> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        // Explicit well-known cross-ecosystem links (e.g., VALORANT <-> Riot Vanguard)
        let lower_name = entity_name.to_ascii_lowercase();
        let mut extra_tokens: Vec<String> = extract_name_tokens(entity_name);
        if lower_name.contains("valorant") || lower_name.contains("league of legends") {
            extra_tokens.push("vanguard".to_string());
            extra_tokens.push("riot".to_string());
        } else if lower_name.contains("vanguard") {
            extra_tokens.push("valorant".to_string());
            extra_tokens.push("riot".to_string());
        }

        for tok in extra_tokens {
            if let Some(list) = self.by_token.get(&tok) {
                for (cand, bytes) in list {
                    let cand_norm = normalize_win_path_lower(&cand.to_string_lossy());
                    if cand_norm == self_norm
                        || cand_norm.starts_with(&format!("{self_norm}\\"))
                        || self_norm.starts_with(&format!("{cand_norm}\\"))
                    {
                        continue;
                    }
                    if seen.insert(cand_norm) {
                        found.push((
                            format!(
                                "{} ({})",
                                cand.display(),
                                format_bytes(*bytes, SizeUnit::Auto)
                            ),
                            *bytes,
                        ));
                    }
                }
            }
        }

        found.sort_unstable_by_key(|a| std::cmp::Reverse(a.1));
        found.into_iter().take(3).map(|(s, _)| s).collect()
    }
}

/// Runs a blazing-fast dependency-aware local intelligence scan over `ScanTree` (< 180ms)
/// combining Windows Registry installed-app knowledge, game library awareness, driver/cache rules,
/// orphaned AppData leftover detection, and cross-folder relationship linking!
pub fn run_local_audit(
    tree: &ScanTree,
    unused_days_threshold: u32,
    is_arabic: bool,
) -> SmartAuditReport {
    let installed = InstalledAppsIndex::collect_system();
    run_local_audit_with_apps(
        tree,
        unused_days_threshold,
        is_arabic,
        Utc::now().timestamp(),
        &installed,
    )
}

pub(crate) fn run_local_audit_with_apps(
    tree: &ScanTree,
    unused_days_threshold: u32,
    is_ar: bool,
    now_secs: i64,
    installed: &InstalledAppsIndex,
) -> SmartAuditReport {
    let link_index = EcosystemLinkIndex::build(tree);
    let mut findings: Vec<AuditFinding> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();

    let mut stack: Vec<(NodeId, PathBuf, usize)> = Vec::with_capacity(512);
    stack.push((tree.root, tree.root_path.clone(), 0));

    let mut unused_candidates: Vec<(NodeId, PathBuf, u64, u64, u64, u32, bool)> = Vec::new();
    struct OrphanCandidate {
        id: NodeId,
        path: PathBuf,
        name: String,
        allocated: u64,
        size: u64,
        file_count: u64,
        days_old: Option<u32>,
    }
    let mut orphan_candidates: Vec<OrphanCandidate> = Vec::new();

    while let Some((id, path, depth)) = stack.pop() {
        let Some(node) = tree.get(id) else {
            continue;
        };
        if node.parent.is_none() && id != tree.root {
            continue;
        }
        let alloc = node.allocated.max(node.size);
        if id != tree.root && alloc < MIN_FINDING_BYTES {
            continue;
        }

        let norm = normalize_win_path_lower(&path.to_string_lossy());
        let rel = strip_drive_prefix(&norm).trim_matches('\\').to_string();
        let days_old = days_since(now_secs, node.modified);

        // 1. Known Windows / Driver / Game / AI Weights / VM / App / Dev cleanup rules
        let mut captured_whole_subtree = false;
        if id != tree.root
            && let Some(rule_hit) = match_known_pattern(
                &rel,
                node.is_dir,
                &node.name,
                alloc,
                days_old,
                unused_days_threshold,
                is_ar,
            )
        {
            if seen_paths.insert(norm.clone()) {
                let related = link_index.related_for(&path, &node.name);
                let mut finding = AuditFinding {
                    id: format!("local_{id}"),
                    title: rule_hit.title,
                    path: path.clone(),
                    node_id: Some(id),
                    allocated: node.allocated,
                    size: node.size,
                    file_count: node.file_count,
                    days_unused: days_old,
                    category: rule_hit.category,
                    safety: rule_hit.safety,
                    reason: rule_hit.reason,
                    impact: rule_hit.impact,
                    action_hint: rule_hit.action_hint,
                    related_paths: related,
                    app_status: rule_hit.app_status,
                    source: FindingSource::LocalHeuristic,
                    selected_for_clean: rule_hit.safety == SafetyLevel::Safe,
                };
                apply_safety_guardrail(&mut finding);
                findings.push(finding);
            }
            captured_whole_subtree = rule_hit.consume_subtree;
        }

        if captured_whole_subtree {
            continue;
        }

        // 2. Orphaned AppData / ProgramData Leftover Detection (apps NOT in Windows Installed list!)
        if id != tree.root
            && node.is_dir
            && alloc >= MIN_ORPHAN_APPDATA_BYTES
            && is_direct_vendor_data_dir(&rel)
            && !installed.matches_folder_or_vendor(&node.name, &norm)
            && days_old.is_none_or(|d| d >= 30)
            && protected_system_reason(&path).is_none()
        {
            orphan_candidates.push(OrphanCandidate {
                id,
                path: path.clone(),
                name: node.name.clone(),
                allocated: node.allocated,
                size: node.size,
                file_count: node.file_count,
                days_old,
            });
        }

        // 3. Dormant / Unused Large Items (untouched >= threshold days)
        if id != tree.root
            && alloc >= MIN_UNUSED_ITEM_BYTES
            && let Some(days) = days_old
            && days >= unused_days_threshold
            && protected_system_reason(&path).is_none()
            && !rel.starts_with("windows\\")
            && !is_root_container_dir(&rel)
        {
            let is_leaf_or_project = !node.is_dir || (2..=5).contains(&depth);
            if is_leaf_or_project {
                unused_candidates.push((
                    id,
                    path.clone(),
                    node.allocated,
                    node.size,
                    node.file_count,
                    days,
                    node.is_dir,
                ));
            }
        }

        if node.is_dir && depth < 10 {
            for &cid in &node.children {
                let Some(child) = tree.get(cid) else {
                    continue;
                };
                let child_path = if tree.is_virtual_root {
                    if let Some(mp) = tree.virtual_mount_path(cid) {
                        mp.to_path_buf()
                    } else {
                        path.join(&child.name)
                    }
                } else {
                    path.join(&child.name)
                };
                stack.push((cid, child_path, depth + 1));
            }
        }
    }

    // Add top Orphaned AppData/ProgramData Leftovers
    orphan_candidates.sort_unstable_by_key(|a| std::cmp::Reverse(a.allocated));
    for OrphanCandidate {
        id,
        path,
        name,
        allocated,
        size,
        file_count,
        days_old,
    } in orphan_candidates.into_iter().take(8)
    {
        let norm = normalize_win_path_lower(&path.to_string_lossy());
        if seen_paths.contains(&norm) {
            continue;
        }
        let related = link_index.related_for(&path, &name);
        // If it still has an active folder in Program Files, it's probably a portable/installed app, not an orphan!
        let has_program_files_link = related.iter().any(|r| {
            let l = r.to_ascii_lowercase();
            l.contains("program files")
        });
        if has_program_files_link {
            continue;
        }
        seen_paths.insert(norm);
        let age_note = days_old
            .map(|d| format_age_human(d, is_ar))
            .unwrap_or_else(|| "?".to_string());
        let (title, reason, impact, hint, status) = if is_ar {
            (
                format!("بقايا تطبيق غير مثبّت: {name}"),
                format!(
                    "مجلد بيانات ضخم لبرنامج \"{name}\" غير موجود حالياً في قائمة البرامج المثبّتة على ويندوز (آخر تعديل: {age_note}). غالباً بقايا من برنامج أو لعبة تم حذفها سابقاً."
                ),
                "منخفض التأثير — تأكد فقط أنك لا تستخدم نسخة محمولة (Portable) من هذا البرنامج."
                    .to_string(),
                "راجع أو اسأل الـ AI قبل الحذف".to_string(),
                "بقايا تطبيق محذوف".to_string(),
            )
        } else {
            (
                format!("Possible Uninstalled App Leftover: {name}"),
                format!(
                    "Heavy AppData/ProgramData folder for \"{name}\" with no matching entry in Windows Installed Programs (last modified: {age_note}). Likely left behind after uninstalling an app or game."
                ),
                "Low impact unless you run a portable copy of this app.".to_string(),
                "Review or Ask AI before recycling".to_string(),
                "Uninstalled Leftover".to_string(),
            )
        };

        let mut finding = AuditFinding {
            id: format!("orphan_{id}"),
            title,
            path,
            node_id: Some(id),
            allocated,
            size,
            file_count,
            days_unused: days_old,
            category: FindingCategory::OrphanLeftover,
            safety: SafetyLevel::Caution,
            reason,
            impact,
            action_hint: hint,
            related_paths: related,
            app_status: Some(status),
            source: FindingSource::LocalHeuristic,
            selected_for_clean: false,
        };
        apply_safety_guardrail(&mut finding);
        findings.push(finding);
    }

    // Add top Dormant / Unused items (deduplicated)
    unused_candidates.sort_unstable_by_key(|a| std::cmp::Reverse(a.2));
    let mut added_unused = 0usize;
    let mut unused_norm_paths: Vec<String> = Vec::new();
    for (id, path, allocated, size, file_count, days, is_dir) in unused_candidates {
        if added_unused >= 12 {
            break;
        }
        let norm = normalize_win_path_lower(&path.to_string_lossy());
        if seen_paths.contains(&norm) {
            continue;
        }
        if unused_norm_paths
            .iter()
            .any(|p| norm.starts_with(&format!("{p}\\")) || p.starts_with(&format!("{norm}\\")))
            || seen_paths
                .iter()
                .any(|p| norm.starts_with(&format!("{p}\\")) || p.starts_with(&format!("{norm}\\")))
        {
            continue;
        }

        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        let is_installer_or_archive = matches!(
            ext.as_str(),
            "iso" | "exe" | "msi" | "msix" | "cab" | "zip" | "rar" | "7z" | "tar" | "gz" | "dmg"
        );
        let category = if is_installer_or_archive {
            FindingCategory::InstallerArchive
        } else if matches!(
            ext.as_str(),
            "mp4" | "mkv" | "mov" | "avi" | "wmv" | "flv" | "webm" | "wav"
        ) {
            FindingCategory::GameMedia
        } else {
            FindingCategory::UnusedOld
        };

        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Unused Item")
            .to_string();
        let related = link_index.related_for(&path, &name);
        let age_str = format_age_human(days, is_ar);
        let (title, reason, impact, hint) = if is_ar {
            let kind = if is_dir { "مجلد" } else { "ملف" };
            (
                format!("{name} (غير مستخدم منذ {age_str})"),
                if is_installer_or_archive {
                    format!(
                        "{kind} أرشيف/مثبّت قديم لم يُعدّل منذ {age_str}. غالباً نسخة تثبيت منسية ويمكن حذفها بأمان."
                    )
                } else {
                    format!(
                        "{kind} كبير لم يتم تعديله منذ {age_str}. راجعه للتأكد إذا كنت لا تزال تحتاجه أو انقله لقرص خارجي."
                    )
                },
                if is_installer_or_archive {
                    "لا يؤثر على البرامج المثبّتة حالياً.".to_string()
                } else {
                    "ملفات شخصية/مشاريع قديمة — يُحفظ في سلة المحذوفات.".to_string()
                },
                "راجع أو اسأل الـ AI".to_string(),
            )
        } else {
            let kind = if is_dir { "Folder" } else { "File" };
            (
                format!("{name} (Unused for {age_str})"),
                if is_installer_or_archive {
                    format!(
                        "Old installer/archive untouched for {age_str}. Usually left behind after installation or extraction."
                    )
                } else {
                    format!(
                        "Large {kind} not modified for {age_str}. Review whether you still need it or move it to backup storage."
                    )
                },
                if is_installer_or_archive {
                    "No impact on already installed software.".to_string()
                } else {
                    "Personal/project data — moved safely to Recycle Bin if deleted.".to_string()
                },
                "Inspect or Ask AI before recycling".to_string(),
            )
        };

        seen_paths.insert(norm.clone());
        unused_norm_paths.push(norm);
        let mut finding = AuditFinding {
            id: format!("unused_{id}"),
            title,
            path,
            node_id: Some(id),
            allocated,
            size,
            file_count,
            days_unused: Some(days),
            category,
            safety: SafetyLevel::Caution,
            reason,
            impact,
            action_hint: hint,
            related_paths: related,
            app_status: Some(if is_ar {
                "غير مستخدم".into()
            } else {
                "Dormant".into()
            }),
            source: FindingSource::LocalHeuristic,
            selected_for_clean: false,
        };
        apply_safety_guardrail(&mut finding);
        findings.push(finding);
        added_unused += 1;
    }

    findings.sort_by(|a, b| {
        a.safety
            .cmp(&b.safety)
            .then_with(|| b.allocated.cmp(&a.allocated))
    });

    SmartAuditReport {
        findings,
        ai_summary: None,
        ai_model_used: None,
        installed_apps_count: installed.apps.len(),
        generated_at_secs: now_secs,
        scanned_target_label: tree.root_path.to_string_lossy().to_string(),
    }
}

struct RuleHit {
    title: String,
    category: FindingCategory,
    safety: SafetyLevel,
    reason: String,
    impact: String,
    action_hint: String,
    app_status: Option<String>,
    consume_subtree: bool,
}

#[allow(clippy::too_many_arguments)]
fn match_known_pattern(
    rel: &str,
    is_dir: bool,
    name: &str,
    alloc: u64,
    days_old: Option<u32>,
    unused_days_threshold: u32,
    is_ar: bool,
) -> Option<RuleHit> {
    let lower_name = name.to_ascii_lowercase();

    // ── 1. Installed / Unused Games (Steam, Epic, Riot, Xbox, Battle.net, EA, Ubisoft, GOG) ──
    if is_dir
        && alloc >= MIN_GAME_BYTES
        && let Some(launcher) = detect_game_folder_launcher(rel)
    {
        let is_unused = days_old.is_some_and(|d| d >= unused_days_threshold);
        if is_unused || alloc >= 15 * 1024 * 1024 * 1024 {
            let age_note = days_old
                .map(|d| format_age_human(d, is_ar))
                .unwrap_or_else(|| "?".to_string());
            return Some(RuleHit {
                title: if is_ar {
                    if is_unused {
                        format!("لعبة غير مستخدمة ({launcher}): {name}")
                    } else {
                        format!("لعبة ضخمة ({launcher}): {name}")
                    }
                } else if is_unused {
                    format!("Unused {launcher} Game: {name}")
                } else {
                    format!("Large {launcher} Game: {name}")
                },
                category: FindingCategory::GameMedia,
                safety: SafetyLevel::Caution,
                reason: if is_ar {
                    format!(
                        "لعبة مثبّتة عبر {launcher} (آخر نشاط للملفات منذ {age_note}). اللعبة مرتبطة بملفات تخزين/إعدادات داخل AppData أو Saved Games."
                    )
                } else {
                    format!(
                        "Installed {launcher} game (files untouched for {age_note}). Linked to launcher manifest, shader caches, and usually saves in Saved Games / AppData."
                    )
                },
                impact: if is_ar {
                    format!(
                        "لحذف نظيف بدون ترك بقايا في القائمة، أزلها من داخل {launcher} (تبقى تخزينات السحابة محفوظة)."
                    )
                } else {
                    format!(
                        "Uninstall via {launcher} for a clean removal (cloud saves stay intact)."
                    )
                },
                action_hint: format!("Uninstall in {launcher}"),
                app_status: Some(if is_unused {
                    if is_ar {
                        format!("لعبة غير مستخدمة • {launcher}")
                    } else {
                        format!("Unused Game • {launcher}")
                    }
                } else {
                    format!("Game • {launcher}")
                }),
                consume_subtree: true,
            });
        }
    }

    // ── 2. GPU & Hardware Driver Extracted Installers (Safe!) ──
    if is_dir
        && matches!(
            rel,
            "nvidia"
                | "amd"
                | "intel\\extremegraphics"
                | "programdata\\nvidia corporation\\downloader"
                | "program files\\nvidia corporation\\installer2"
                | "swsetup"
                | "dell\\drivers"
                | "drivers"
                | "drp"
        )
    {
        return Some(RuleHit {
            title: if is_ar {
                format!("بقايا تثبيت درايفرات ({name})")
            } else {
                format!("Extracted Driver Setup Cache ({name})")
            },
            category: FindingCategory::DriverLeftover,
            safety: SafetyLevel::Safe,
            reason: if is_ar {
                "ملفات فك ضغط مؤقتة لتعريفات كرت الشاشة/الجهاز بعد انتهاء التثبيت. التعريف النشط موجود داخل Windows DriverStore."
                    .to_string()
            } else {
                "Unpacked GPU/hardware driver installer files left over after setup. Active drivers run from Windows DriverStore."
                    .to_string()
            },
            impact: if is_ar {
                "صفر تأثير على كرت الشاشة أو التعريفات المثبّتة.".to_string()
            } else {
                "Zero impact on installed hardware or GPU drivers.".to_string()
            },
            action_hint: if is_ar {
                "آمن للحذف بالكامل".to_string()
            } else {
                "Safe to move to Recycle Bin".to_string()
            },
            app_status: Some(if is_ar {
                "بقايا درايفر".into()
            } else {
                "Driver Leftover".into()
            }),
            consume_subtree: true,
        });
    }

    // ── 3. Active Windows DriverStore (Protected informational note if huge > 2 GB!) ──
    if is_dir
        && rel == "windows\\system32\\driverstore\\filerepository"
        && alloc >= 2 * 1024 * 1024 * 1024
    {
        return Some(RuleHit {
            title: if is_ar {
                "مخزن تعريفات ويندوز (DriverStore — محمي)".to_string()
            } else {
                "Windows DriverStore FileRepository (Protected)".to_string()
            },
            category: FindingCategory::DriverLeftover,
            safety: SafetyLevel::DoNotDelete,
            reason: if is_ar {
                "يحتوي على جميع تعريفات الجهاز النشطة والنسخ القديمة منها. لا تحذفه يدوياً أبداً! نظّف النسخ القديمة عبر Disk Cleanup (Device driver packages) أو pnputil."
                    .to_string()
            } else {
                "Stores active and superseded Windows driver packages. NEVER delete manually — prune old versions safely using Disk Cleanup ('Device driver packages') or pnputil."
                    .to_string()
            },
            impact: if is_ar {
                "خطير جداً إذا حُذف يدوياً — قد يعطل الشاشة أو الشبكة أو الإقلاع!".to_string()
            } else {
                "CRITICAL: Manual deletion can break GPU, network, or Windows boot!".to_string()
            },
            action_hint: "Use Windows Disk Cleanup or pnputil".to_string(),
            app_status: Some(if is_ar {
                "درايفرات النظام (محمي)".into()
            } else {
                "Active System Drivers".into()
            }),
            consume_subtree: true,
        });
    }

    // ── 4. AI / ML Local Model Weights (Ollama, HuggingFace, LM Studio, ComfyUI) ──
    if is_dir
        && alloc >= 500 * 1024 * 1024
        && (rel.ends_with("\\.ollama\\models")
            || rel.ends_with("\\.cache\\huggingface")
            || rel.ends_with("\\.lmstudio\\models")
            || rel.ends_with("\\comfyui\\models")
            || rel.ends_with("\\stable-diffusion-webui\\models"))
    {
        return Some(RuleHit {
            title: if is_ar {
                format!("نماذج ذكاء اصطناعي محلية ({name})")
            } else {
                format!("Local AI Model Weights ({name})")
            },
            category: FindingCategory::AiWeightsVm,
            safety: SafetyLevel::Caution,
            reason: if is_ar {
                "يحتوي على أوزان موديلات AI محلية ضخمة (GGUF / Safetensors). يمكن حذف الموديلات التي لم تعد تستخدمها أو إعادة تحميلها لاحقاً."
                    .to_string()
            } else {
                "Stores large downloaded local AI model weights (GGUF / Safetensors). Unused models can be removed safely and re-downloaded anytime."
                    .to_string()
            },
            impact: if is_ar {
                "يحذف الموديلات المحلية المحمّلة (يمكن إعادة تنزيلها لاحقاً).".to_string()
            } else {
                "Removes local downloaded AI models (re-downloadable anytime).".to_string()
            },
            action_hint: "Manage via Ollama / LM Studio or inspect subfolders".to_string(),
            app_status: Some("Local AI Models".to_string()),
            consume_subtree: true,
        });
    }

    // ── 5. Virtual Machines, Docker, WSL2, Android Emulators ──
    if (is_dir
        && alloc >= 1024 * 1024 * 1024
        && (rel.ends_with("\\.android\\avd")
            || rel.ends_with("\\appdata\\local\\docker\\wsl")
            || rel.contains("\\dockerdesktopwsl")))
        || (!is_dir && lower_name == "ext4.vhdx" && alloc >= 1024 * 1024 * 1024)
    {
        return Some(RuleHit {
            title: if is_ar {
                format!("قرص افتراضي / Docker / WSL ({name})")
            } else {
                format!("Virtual Disk / WSL2 / Emulator ({name})")
            },
            category: FindingCategory::AiWeightsVm,
            safety: SafetyLevel::Caution,
            reason: if is_ar {
                "قرص افتراضي مرتبط بـ WSL2 أو Docker أو محاكي Android. يحتوي على أنظمة وبيانات الحاويات ولا يجب حذفه أثناء التشغيل."
                    .to_string()
            } else {
                "Virtual disk image linked to WSL2, Docker Desktop, or Android Emulator. Contains Linux/container filesystems — never delete while running."
                    .to_string()
            },
            impact: if is_ar {
                "سيحذف جميع حاويات Docker أو بيانات Linux/المحاكي — استخدم `docker system prune` أولاً.".to_string()
            } else {
                "Erases WSL/Docker/AVD data — try `docker system prune` or `Optimize-VHD` first."
                    .to_string()
            },
            action_hint: "Use docker system prune / wsl --unregister".to_string(),
            app_status: Some("VM / Container".to_string()),
            consume_subtree: true,
        });
    }

    // ── 6. Creative Video / Media Caches (Adobe Media Cache, DaVinci CacheClip, CapCut) ──
    if is_dir
        && (rel.ends_with("\\adobe\\common\\media cache files")
            || rel.ends_with("\\adobe\\common\\media cache")
            || rel.ends_with("\\cacheclip")
            || rel.ends_with("\\capcut\\user data\\cache"))
    {
        return Some(RuleHit {
            title: if is_ar {
                format!("كاش مونتاج وفيديو ({name})")
            } else {
                format!("Video Editor Media Cache ({name})")
            },
            category: FindingCategory::TempCache,
            safety: SafetyLevel::Safe,
            reason: if is_ar {
                "ملفات رندر ومعاينة مؤقتة لبرامج المونتاج (Adobe / DaVinci / CapCut). لا تمس مشاريعك الأصلية ويعيد البرنامج بناءها عند فتح المشروع."
                    .to_string()
            } else {
                "Temporary render/preview media cache for video editors (Adobe/DaVinci/CapCut). Does NOT delete your projects or source footage."
                    .to_string()
            },
            impact: if is_ar {
                "آمن تماماً — سيعيد برنامج المونتاج توليد المعاينات فقط للمشاريع المفتوحة."
                    .to_string()
            } else {
                "Safe — editor only regenerates previews for projects you reopen.".to_string()
            },
            action_hint: "Safe to clear (close editor first)".to_string(),
            app_status: Some("Media Cache".to_string()),
            consume_subtree: true,
        });
    }

    // ── 7. Windows.old / Upgrade Leftovers ──
    if is_dir && matches!(rel, "windows.old" | "$windows.~bt" | "$windows.~ws") {
        return Some(RuleHit {
            title: if is_ar {
                format!("ملفات تحديث ويندوز السابقة ({name})")
            } else {
                format!("Previous Windows Upgrade Backup ({name})")
            },
            category: FindingCategory::TempCache,
            safety: SafetyLevel::Caution,
            reason: if is_ar {
                "نسخة احتياطية من إصدار ويندوز السابق للرجوع إليه بعد التحديث. إذا كان جهازك يعمل بشكل ممتاز يمكنك إزالتها عبر Disk Cleanup."
                    .to_string()
            } else {
                "Backup of your previous Windows build used only for rollback. Safe to reclaim via Storage Sense / Disk Cleanup if Windows runs fine."
                    .to_string()
            },
            impact: if is_ar {
                "يلغي فقط إمكانية الرجوع لإصدار ويندوز السابق.".to_string()
            } else {
                "Only removes Windows version rollback option.".to_string()
            },
            action_hint: "Remove via Disk Cleanup / Storage Sense".to_string(),
            app_status: Some("Windows Upgrade".to_string()),
            consume_subtree: true,
        });
    }

    // ── 8. Windows Temp, Update Downloads, Delivery Optimization, Crash Dumps, GPU Shader Caches ──
    if is_dir
        && (rel == "windows\\temp"
            || rel == "windows\\softwaredistribution\\download"
            || rel == "windows\\minidump"
            || rel == "windows\\livekernelreports"
            || rel == "programdata\\microsoft\\windows\\wer"
            || rel.ends_with("\\deliveryoptimization\\cache")
            || rel.ends_with("\\appdata\\local\\temp")
            || rel.ends_with("\\appdata\\local\\crashdumps")
            || rel.ends_with("\\appdata\\local\\d3dscache")
            || rel.ends_with("\\appdata\\local\\nvidia\\dxcache")
            || rel.ends_with("\\appdata\\local\\nvidia\\glcache")
            || rel.ends_with("\\appdata\\local\\amd\\dxcache")
            || rel.ends_with("\\appdata\\locallow\\nvidia\\perdriverversion\\dxcache"))
    {
        return Some(RuleHit {
            title: if is_ar {
                format!("ملفات مؤقتة / كاش نظام ({name})")
            } else {
                format!("Temporary & Shader Cache ({name})")
            },
            category: FindingCategory::TempCache,
            safety: SafetyLevel::Safe,
            reason: if is_ar {
                "ملفات مؤقتة أو تقارير أعطال أو كاش رسوميات (Shaders) وتحديثات يعيد ويندوز بناءها تلقائياً."
                    .to_string()
            } else {
                "Temporary files, crash dumps, Windows Update staging, or regenerable GPU shader caches."
                    .to_string()
            },
            impact: if is_ar {
                "صفر تأثير — يعيد النظام بناء ما يحتاجه تلقائياً.".to_string()
            } else {
                "Zero negative impact — regenerated automatically when needed.".to_string()
            },
            action_hint: "Safe to recycle".to_string(),
            app_status: Some("System Cache".to_string()),
            consume_subtree: true,
        });
    }

    if !is_dir && rel == "windows\\memory.dmp" {
        return Some(RuleHit {
            title: if is_ar {
                "ملف تقرير الشاشة الزرقاء (MEMORY.DMP)".to_string()
            } else {
                "Windows Crash Memory Dump (MEMORY.DMP)".to_string()
            },
            category: FindingCategory::TempCache,
            safety: SafetyLevel::Safe,
            reason: if is_ar {
                "لقطة ذاكرة ضخمة أُنشئت عند حدوث شاشة زرقاء (BSOD) سابقة للتشخيص فقط.".to_string()
            } else {
                "Full RAM dump created after a past Blue Screen crash for debugging only."
                    .to_string()
            },
            impact: if is_ar {
                "صفر تأثير — ملف تشخيص قديم فقط.".to_string()
            } else {
                "Zero impact — old diagnostic dump only.".to_string()
            },
            action_hint: "Safe to delete".to_string(),
            app_status: Some("Crash Dump".to_string()),
            consume_subtree: true,
        });
    }

    // ── 9. Browser, Chat & Messaging Caches (Chrome, Edge, Brave, Discord, Spotify, Telegram) ──
    if is_dir
        && (rel.ends_with("\\cache\\cache_data")
            || rel.ends_with("\\code cache")
            || rel.ends_with("\\gpucache")
            || rel.ends_with("\\service worker\\cachestorage")
            || rel.ends_with("\\discord\\cache")
            || rel.ends_with("\\spotify\\data")
            || rel.ends_with("\\telegram desktop\\tdata\\user_data"))
    {
        return Some(RuleHit {
            title: if is_ar {
                format!("كاش متصفح / تطبيق ({name})")
            } else {
                format!("Browser / Messaging App Cache ({name})")
            },
            category: FindingCategory::TempCache,
            safety: SafetyLevel::Safe,
            reason: if is_ar {
                "ملفات تخزين مؤقت للصور والوسائط يعيد التطبيق تحميلها بدون فقدان تسجيل الدخول أو المحادثات."
                    .to_string()
            } else {
                "Cached web/media assets rebuilt automatically without removing logins, chats, or settings."
                    .to_string()
            },
            impact: if is_ar {
                "صفر تأثير على حساباتك أو إعداداتك.".to_string()
            } else {
                "Zero impact on logins, history, or settings.".to_string()
            },
            action_hint: "Safe to recycle".to_string(),
            app_status: Some("App Cache".to_string()),
            consume_subtree: true,
        });
    }

    // ── 10. Package Manager & Developer Caches (Safe!) ──
    if is_dir
        && (rel.ends_with("\\appdata\\local\\pip\\cache")
            || rel.ends_with("\\appdata\\local\\npm-cache")
            || rel.ends_with("\\appdata\\roaming\\npm-cache")
            || rel.ends_with("\\appdata\\local\\yarn\\cache")
            || rel.ends_with("\\appdata\\local\\pnpm\\store")
            || rel.ends_with("\\.nuget\\packages")
            || rel.ends_with("\\.gradle\\caches")
            || rel.ends_with("\\.cargo\\registry\\cache")
            || rel.ends_with("\\appdata\\local\\uv\\cache"))
    {
        return Some(RuleHit {
            title: if is_ar {
                format!("كاش حزم المطورين ({name})")
            } else {
                format!("Developer Package Cache ({name})")
            },
            category: FindingCategory::BuildArtifact,
            safety: SafetyLevel::Safe,
            reason: if is_ar {
                "نسخ مخبأة من مكتبات البرمجة تُحمّل مجدداً تلقائياً عند الحاجة.".to_string()
            } else {
                "Cached developer packages re-downloaded automatically on demand.".to_string()
            },
            impact: if is_ar {
                "صفر تأثير على الكود — قد يطول أول بناء قليلاً فقط.".to_string()
            } else {
                "Zero impact on source code — next build just re-fetches needed packages."
                    .to_string()
            },
            action_hint: "Safe to clear".to_string(),
            app_status: Some("Dev Cache".to_string()),
            consume_subtree: true,
        });
    }

    // ── 11. Stale Build Artifacts (`node_modules`, Rust `target`, `__pycache__`, `.venv`) ──
    if is_dir
        && matches!(
            lower_name.as_str(),
            "node_modules" | "target" | "__pycache__"
        )
        && alloc >= 80 * 1024 * 1024
    {
        let stale = days_old.is_some_and(|d| d >= 45);
        if lower_name == "__pycache__" || stale || alloc >= 500 * 1024 * 1024 {
            let age_note = days_old
                .map(|d| format_age_human(d, is_ar))
                .unwrap_or_default();
            return Some(RuleHit {
                title: if is_ar {
                    format!("ملفات بناء مشروع ({name})")
                } else {
                    format!("Rebuildable Project Artifacts ({name})")
                },
                category: FindingCategory::BuildArtifact,
                safety: if lower_name == "__pycache__" || stale {
                    SafetyLevel::Safe
                } else {
                    SafetyLevel::Caution
                },
                reason: if is_ar {
                    format!(
                        "مجلد مكتبات/بناء برمجي مرتبط بمشروع برمجي وقابل لإعادة التوليد بأمر واحد (npm install / cargo build). آخر تعديل: {age_note}."
                    )
                } else {
                    format!(
                        "Regenerable build/dependency folder linked to a code project (rebuilt via npm install / cargo build). Last modified: {age_note}."
                    )
                },
                impact: if is_ar {
                    "لا يمس كود المشروع — أعد البناء عند العودة للمشروع.".to_string()
                } else {
                    "Source code stays intact; just run install/build when reopening project."
                        .to_string()
                },
                action_hint: "Safe for inactive projects".to_string(),
                app_status: Some("Build Artifacts".to_string()),
                consume_subtree: true,
            });
        }
    }

    // ── 12. Steam / Game Launcher Caches ──
    if is_dir
        && (rel.ends_with("\\steamapps\\downloading")
            || rel.ends_with("\\steamapps\\shadercache")
            || rel.ends_with("\\steam\\appcache\\httpcache"))
    {
        return Some(RuleHit {
            title: if is_ar {
                format!("كاش ألعاب Steam ({name})")
            } else {
                format!("Steam Cache / Temp Downloads ({name})")
            },
            category: FindingCategory::GameMedia,
            safety: SafetyLevel::Safe,
            reason: if is_ar {
                "ملفات تحميل مؤقتة أو كاش شيدرز لمنصة Steam، يعيد Steam بناءها تلقائياً بدون حذف الألعاب أو التخزينات."
                    .to_string()
            } else {
                "Temporary Steam download staging or shader cache. Rebuilt automatically without touching games or saves."
                    .to_string()
            },
            impact: if is_ar {
                "صفر تأثير على ألعابك وتخزيناتك.".to_string()
            } else {
                "Zero impact on installed games or saves.".to_string()
            },
            action_hint: "Safe to clear (close Steam first)".to_string(),
            app_status: Some("Launcher Cache".to_string()),
            consume_subtree: true,
        });
    }

    // ── 13. Hibernation / Pagefile Informational Note (Protected!) ──
    if !is_dir && matches!(rel, "hiberfil.sys" | "pagefile.sys") && alloc >= 1024 * 1024 * 1024 {
        return Some(RuleHit {
            title: if is_ar {
                format!("ملف نظام ويندوز ({name} — محمي)")
            } else {
                format!("Windows System File ({name} — Protected)")
            },
            category: FindingCategory::SystemProtected,
            safety: SafetyLevel::DoNotDelete,
            reason: if is_ar {
                if rel == "hiberfil.sys" {
                    "ملف السبات (Hibernation) لويندوز. لا تحذفه يدوياً؛ لتعطيله بأمان نفّذ كمسؤول: powercfg /h off"
                        .to_string()
                } else {
                    "ملف الذاكرة الافتراضية لويندوز (Virtual Memory). ضروري لاستقرار النظام."
                        .to_string()
                }
            } else if rel == "hiberfil.sys" {
                "Windows Hibernation file. Never delete manually; run `powercfg /h off` as Admin if you don't use Hibernate."
                    .to_string()
            } else {
                "Windows Virtual Memory paging file. Essential for OS stability.".to_string()
            },
            impact: if rel == "hiberfil.sys" {
                "Use `powercfg /h off` as Admin instead of deleting.".to_string()
            } else {
                "Protected OS file — keep.".to_string()
            },
            action_hint: if rel == "hiberfil.sys" {
                "Run `powercfg /h off` in Admin Terminal".to_string()
            } else {
                "Protected OS file".to_string()
            },
            app_status: Some("Windows Core".to_string()),
            consume_subtree: true,
        });
    }

    None
}

fn detect_game_folder_launcher(rel: &str) -> Option<&'static str> {
    for (marker, launcher) in [
        ("\\steamapps\\common\\", "Steam"),
        ("steamapps\\common\\", "Steam"),
        ("\\epic games\\", "Epic Games"),
        ("epic games\\", "Epic Games"),
        ("\\riot games\\", "Riot Games"),
        ("riot games\\", "Riot Games"),
        ("xboxgames\\", "Xbox / Game Pass"),
        ("\\xboxgames\\", "Xbox / Game Pass"),
        ("\\gog galaxy\\games\\", "GOG"),
        ("\\ubisoft game launcher\\games\\", "Ubisoft"),
        ("\\ea games\\", "EA"),
    ] {
        if let Some(pos) = rel.find(marker) {
            let after = &rel[pos + marker.len()..];
            // Direct child game folder only (no deeper subdirectories)
            if !after.is_empty() && !after.contains('\\') {
                return Some(launcher);
            }
        }
    }
    None
}

fn is_direct_vendor_data_dir(rel: &str) -> bool {
    if let Some(rest) = rel.strip_prefix("programdata\\") {
        return !rest.is_empty() && !rest.contains('\\');
    }
    for marker in [
        "\\appdata\\local\\",
        "\\appdata\\roaming\\",
        "\\appdata\\locallow\\",
    ] {
        if let Some(pos) = rel.find(marker) {
            let after = &rel[pos + marker.len()..];
            if !after.is_empty() && !after.contains('\\') {
                return true;
            }
        }
    }
    false
}

/// Builds a rich, dependency-aware full-device Disk Intelligence Dossier bounded cleanly to
/// `max_chars` so it NEVER exceeds provider prompt limits (e.g. InstantFree's 16,000-char cap
/// or Groq's 8k TPM free tier) while packing maximum signal per character!
pub fn build_ai_disk_dossier(
    tree: &ScanTree,
    local_report: &SmartAuditReport,
    privacy: &PathPrivacyMap,
    unused_days_threshold: u32,
    max_chars: usize,
) -> String {
    let now = Utc::now().timestamp();
    let root = tree.root_node();
    let installed = InstalledAppsIndex::collect_system();
    let compact = max_chars <= 10_000;
    let mut out = String::with_capacity(max_chars.min(12_000));

    out.push_str("=== WINDOWS DISK & DEPENDENCY SNAPSHOT ===\n");
    out.push_str(&format!(
        "Target: {} | Alloc: {} | Files: {} | Folders: {}\n",
        privacy.redact(&tree.root_path.to_string_lossy()),
        format_bytes(root.allocated, SizeUnit::Auto),
        format_count(root.file_count),
        format_count(root.folder_count),
    ));
    if tree.stats.drive_total_bytes > 0 {
        out.push_str(&format!(
            "Drive: {} total, {} free ({})\n",
            format_bytes(tree.stats.drive_total_bytes, SizeUnit::Auto),
            format_bytes(tree.stats.drive_free_bytes, SizeUnit::Auto),
            tree.stats.fs_name
        ));
    }

    // Concise installed Windows apps list so AI distinguishes installed vs uninstalled leftovers
    if !installed.apps.is_empty() {
        let app_limit = if compact { 32 } else { 55 };
        out.push_str(&format!(
            "\nINSTALLED APPS ({} total): ",
            installed.apps.len()
        ));
        let names: Vec<&str> = installed
            .apps
            .iter()
            .take(app_limit)
            .map(|a| a.display_name.as_str())
            .collect();
        let joined = names.join(", ");
        let cap = if compact { 900 } else { 1800 };
        out.push_str(&truncate_utf8_chars(&joined, cap));
        out.push('\n');
    }

    let mut heavy_dirs: Vec<(String, u64, u64, Option<u32>, usize)> = Vec::new();
    let mut driver_related: Vec<(String, u64, u64, Option<u32>)> = Vec::new();
    let mut game_folders: Vec<(String, &'static str, u64, Option<u32>)> = Vec::new();
    let mut appdata_heavy: Vec<(String, u64, Option<u32>, bool)> = Vec::new();
    let mut dormant_items: Vec<(String, u64, u32, bool)> = Vec::new();

    let mut stack: Vec<(NodeId, PathBuf, usize)> = vec![(tree.root, tree.root_path.clone(), 0)];
    while let Some((id, path, depth)) = stack.pop() {
        let Some(node) = tree.get(id) else {
            continue;
        };
        if node.parent.is_none() && id != tree.root {
            continue;
        }
        let alloc = node.allocated.max(node.size);
        if id != tree.root && alloc < 25 * 1024 * 1024 {
            continue;
        }

        let path_str = path.to_string_lossy().to_string();
        let norm = normalize_win_path_lower(&path_str);
        let rel = strip_drive_prefix(&norm).trim_matches('\\');
        let days = days_since(now, node.modified);

        if id != tree.root && node.is_dir {
            if (1..=4).contains(&depth) {
                heavy_dirs.push((
                    privacy.redact(&path_str),
                    alloc,
                    node.file_count,
                    days,
                    depth,
                ));
            }
            if let Some(launcher) = detect_game_folder_launcher(rel)
                && alloc >= 200 * 1024 * 1024
            {
                game_folders.push((privacy.redact(&path_str), launcher, alloc, days));
            }
            if depth <= 5
                && (norm.contains("driver")
                    || norm.contains("\\nvidia")
                    || norm.contains("\\amd")
                    || norm.contains("\\intel")
                    || norm.contains("\\realtek")
                    || norm.contains("\\swsetup")
                    || norm.contains("\\vanguard"))
            {
                driver_related.push((privacy.redact(&path_str), alloc, node.file_count, days));
            }
            if norm.contains("\\appdata\\") && (3..=6).contains(&depth) && alloc >= 80 * 1024 * 1024
            {
                let is_installed = installed.matches_folder_or_vendor(&node.name, &norm);
                appdata_heavy.push((privacy.redact(&path_str), alloc, days, is_installed));
            }
        }

        if id != tree.root
            && alloc >= 150 * 1024 * 1024
            && let Some(d) = days
            && d >= unused_days_threshold
            && (2..=6).contains(&depth)
            && protected_system_reason(&path).is_none()
        {
            dormant_items.push((privacy.redact(&path_str), alloc, d, node.is_dir));
        }

        if node.is_dir && depth < 6 {
            for &cid in &node.children {
                let Some(child) = tree.get(cid) else {
                    continue;
                };
                let child_path = if tree.is_virtual_root {
                    if let Some(mp) = tree.virtual_mount_path(cid) {
                        mp.to_path_buf()
                    } else {
                        path.join(&child.name)
                    }
                } else {
                    path.join(&child.name)
                };
                stack.push((cid, child_path, depth + 1));
            }
        }
    }

    let n_heavy = if compact { 20 } else { 34 };
    let n_games = if compact { 12 } else { 18 };
    let n_drivers = if compact { 10 } else { 16 };
    let n_appdata = if compact { 12 } else { 20 };
    let n_files = if compact { 14 } else { 22 };
    let n_dormant = if compact { 12 } else { 18 };
    let n_local = if compact { 8 } else { 12 };

    heavy_dirs.sort_unstable_by_key(|a| std::cmp::Reverse(a.1));
    out.push_str("\nTOP FOLDERS:\n");
    for (p, alloc, files, days, _) in heavy_dirs.iter().take(n_heavy) {
        let age = days.map(|d| format!("{d}d")).unwrap_or_else(|| "?".into());
        out.push_str(&format!(
            "- {p} | {} | {}f | {age}\n",
            format_bytes(*alloc, SizeUnit::Auto),
            format_count(*files)
        ));
    }

    if !game_folders.is_empty() {
        game_folders.sort_unstable_by_key(|a| std::cmp::Reverse(a.2));
        out.push_str("\nGAMES:\n");
        for (p, launcher, alloc, days) in game_folders.iter().take(n_games) {
            let age = days.map(|d| format!("{d}d")).unwrap_or_else(|| "?".into());
            out.push_str(&format!(
                "- [{launcher}] {p} | {} | {age}\n",
                format_bytes(*alloc, SizeUnit::Auto)
            ));
        }
    }

    if !driver_related.is_empty() {
        driver_related.sort_unstable_by_key(|a| std::cmp::Reverse(a.1));
        out.push_str("\nDRIVERS/HARDWARE:\n");
        for (p, alloc, files, days) in driver_related.iter().take(n_drivers) {
            let age = days.map(|d| format!("{d}d")).unwrap_or_else(|| "?".into());
            out.push_str(&format!(
                "- {p} | {} | {}f | {age}\n",
                format_bytes(*alloc, SizeUnit::Auto),
                format_count(*files)
            ));
        }
    }

    if !appdata_heavy.is_empty() {
        appdata_heavy.sort_unstable_by_key(|a| std::cmp::Reverse(a.1));
        out.push_str("\nHEAVY APPDATA:\n");
        for (p, alloc, days, is_inst) in appdata_heavy.iter().take(n_appdata) {
            let age = days.map(|d| format!("{d}d")).unwrap_or_else(|| "?".into());
            let tag = if *is_inst { "inst" } else { "NOT-in-reg" };
            out.push_str(&format!(
                "- [{tag}] {p} | {} | {age}\n",
                format_bytes(*alloc, SizeUnit::Auto)
            ));
        }
    }

    if !tree.analytics.top_files.is_empty() {
        out.push_str("\nTOP FILES:\n");
        for f in tree.analytics.top_files.iter().take(n_files) {
            let p = privacy.redact(&f.full_path.to_string_lossy());
            let age = days_since(now, f.modified)
                .map(|d| format!("{d}d"))
                .unwrap_or_else(|| "?".into());
            out.push_str(&format!(
                "- {p} | {} | {age}\n",
                format_bytes(f.allocated.max(f.size), SizeUnit::Auto)
            ));
        }
    }

    if !dormant_items.is_empty() {
        dormant_items.sort_unstable_by_key(|a| std::cmp::Reverse(a.1));
        out.push_str(&format!("\nUNUSED (>={unused_days_threshold}d):\n"));
        for (p, alloc, days, is_dir) in dormant_items.iter().take(n_dormant) {
            let kind = if *is_dir { "D" } else { "F" };
            out.push_str(&format!(
                "- [{kind}] {p} | {} | {days}d\n",
                format_bytes(*alloc, SizeUnit::Auto)
            ));
        }
    }

    if !local_report.findings.is_empty() {
        out.push_str("\nLOCAL FLAGS:\n");
        for f in local_report.findings.iter().take(n_local) {
            out.push_str(&format!(
                "- [{}] {} ({})\n",
                f.safety.label(),
                privacy.redact(&f.path.to_string_lossy()),
                format_bytes(f.allocated, SizeUnit::Auto)
            ));
        }
    }

    truncate_multiline_budget(&out, max_chars.max(2000))
}

fn truncate_utf8_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(3)).collect();
    out.push_str("...");
    out
}

pub(crate) fn truncate_multiline_budget(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut out = String::with_capacity(max_chars + 32);
    let mut count = 0usize;
    let limit = max_chars.saturating_sub(32);
    for line in s.lines() {
        let len = line.chars().count() + 1;
        if count + len > limit {
            break;
        }
        out.push_str(line);
        out.push('\n');
        count += len;
    }
    out.push_str("...(truncated to fit model limit)\n");
    out
}

/// Rich inspection context for a user-selected file or folder (for "Ask AI: What is this?").
#[derive(Debug, Clone)]
pub struct ItemInspectContext {
    pub node_id: NodeId,
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub allocated: u64,
    pub size: u64,
    pub file_count: u64,
    pub folder_count: u64,
    pub days_old: Option<u32>,
    pub attributes: String,
    pub extension: String,
    pub protected_warning: Option<String>,
    pub local_hint: Option<String>,
    pub related_paths: Vec<String>,
    pub top_children_summary: Vec<(String, u64, bool)>,
}

pub fn build_item_inspect_context(
    tree: &ScanTree,
    node_id: NodeId,
    unused_days_threshold: u32,
    is_ar: bool,
) -> Option<ItemInspectContext> {
    let node = tree.get(node_id)?;
    let path = tree.full_path(node_id);
    let now = Utc::now().timestamp();
    let days_old = days_since(now, node.modified);
    let protected_warning = protected_system_reason(&path).map(str::to_string);

    let norm = normalize_win_path_lower(&path.to_string_lossy());
    let rel = strip_drive_prefix(&norm).trim_matches('\\').to_string();
    let local_hint = match_known_pattern(
        &rel,
        node.is_dir,
        &node.name,
        node.allocated.max(node.size),
        days_old,
        unused_days_threshold,
        is_ar,
    )
    .map(|h| {
        format!(
            "[{}] {}: {} ({})",
            h.safety.label(),
            h.title,
            h.reason,
            h.impact
        )
    });

    let link_index = EcosystemLinkIndex::build(tree);
    let related_paths = link_index.related_for(&path, &node.name);

    let mut children: Vec<(String, u64, bool)> = node
        .children
        .iter()
        .filter_map(|&cid| {
            let c = tree.get(cid)?;
            Some((c.name.clone(), c.allocated.max(c.size), c.is_dir))
        })
        .collect();
    children.sort_unstable_by_key(|a| std::cmp::Reverse(a.1));
    children.truncate(15);

    Some(ItemInspectContext {
        node_id,
        path,
        name: node.name.clone(),
        is_dir: node.is_dir,
        allocated: node.allocated,
        size: node.size,
        file_count: node.file_count,
        folder_count: node.folder_count,
        days_old,
        attributes: node.attributes_string(),
        extension: node.extension(),
        protected_warning,
        local_hint,
        related_paths,
        top_children_summary: children,
    })
}

pub fn format_item_prompt_context(ctx: &ItemInspectContext, privacy: &PathPrivacyMap) -> String {
    let mut s = String::with_capacity(1200);
    s.push_str(&format!(
        "Path: {}\nType: {}\nAllocated: {} (Logical: {})\nFiles: {} | Folders: {}\nAttributes: {}\n",
        privacy.redact(&ctx.path.to_string_lossy()),
        if ctx.is_dir { "Directory" } else { "File" },
        format_bytes(ctx.allocated, SizeUnit::Auto),
        format_bytes(ctx.size, SizeUnit::Auto),
        format_count(ctx.file_count),
        format_count(ctx.folder_count),
        ctx.attributes,
    ));
    if !ctx.extension.is_empty() {
        s.push_str(&format!("Extension: .{}\n", ctx.extension));
    }
    if let Some(d) = ctx.days_old {
        s.push_str(&format!("Last Modified: {d} days ago\n"));
    }
    if let Some(ref warn) = ctx.protected_warning {
        s.push_str(&format!("OS Protection Flag: {warn}\n"));
    }
    if !ctx.related_paths.is_empty() {
        s.push_str("Linked / Related Folders Found on This PC:\n");
        for rp in &ctx.related_paths {
            s.push_str(&format!("  - {}\n", privacy.redact(rp)));
        }
    }
    if !ctx.top_children_summary.is_empty() {
        s.push_str("Largest items inside:\n");
        for (name, bytes, is_dir) in &ctx.top_children_summary {
            let tag = if *is_dir { "DIR" } else { "FILE" };
            s.push_str(&format!(
                "  - [{tag}] {name} ({})\n",
                format_bytes(*bytes, SizeUnit::Auto)
            ));
        }
    }
    s
}

pub(crate) fn normalize_win_path_lower(raw: &str) -> String {
    raw.trim()
        .trim_start_matches(r"\\?\")
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

fn strip_drive_prefix(norm_lower: &str) -> &str {
    let bytes = norm_lower.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        &norm_lower[2..]
    } else {
        norm_lower
    }
}

fn is_root_container_dir(rel: &str) -> bool {
    matches!(
        rel,
        "program files"
            | "program files (x86)"
            | "programdata"
            | "users"
            | "windows"
            | "games"
            | "steamlibrary"
    )
}

pub(crate) fn days_since(now_secs: i64, modified_secs: i64) -> Option<u32> {
    if modified_secs <= 0 || now_secs < modified_secs {
        return None;
    }
    Some(((now_secs - modified_secs) / 86_400) as u32)
}

pub fn format_age_human(days: u32, is_ar: bool) -> String {
    if days >= 365 {
        let yrs = days / 365;
        let rem_months = (days % 365) / 30;
        if is_ar {
            if rem_months > 0 {
                format!("{yrs} سنة و {rem_months} شهر")
            } else {
                format!("{yrs} سنة")
            }
        } else if rem_months > 0 {
            format!("{yrs}y {rem_months}m")
        } else {
            format!("{yrs}y")
        }
    } else if days >= 30 {
        let m = days / 30;
        if is_ar {
            format!("{m} شهر")
        } else {
            format!("{m}mo")
        }
    } else if is_ar {
        format!("{days} يوم")
    } else {
        format!("{days}d")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{FILE_ATTR_DIRECTORY, FsNode, ScanStats};

    fn make_dir(name: &str, modified: i64) -> FsNode {
        FsNode {
            id: 0,
            parent: None,
            name: name.to_string(),
            is_dir: true,
            size: 0,
            allocated: 0,
            file_count: 0,
            folder_count: 0,
            modified,
            attributes: FILE_ATTR_DIRECTORY,
            is_reparse: false,
            is_cloud_offline: false,
            is_compressed: false,
            children: Vec::new(),
        }
    }

    fn make_file(name: &str, bytes: u64, modified: i64) -> FsNode {
        FsNode {
            id: 0,
            parent: None,
            name: name.to_string(),
            is_dir: false,
            size: bytes,
            allocated: bytes,
            file_count: 1,
            folder_count: 0,
            modified,
            attributes: 0,
            is_reparse: false,
            is_cloud_offline: false,
            is_compressed: false,
            children: Vec::new(),
        }
    }

    #[test]
    fn safety_guardrail_blocks_windows_core_and_active_drivers() {
        assert!(protected_system_reason(Path::new(r"C:\")).is_some());
        assert!(protected_system_reason(Path::new(r"C:\Windows\System32")).is_some());
        assert!(
            protected_system_reason(Path::new(
                r"C:\Windows\System32\DriverStore\FileRepository\nv_dispi.inf_amd64"
            ))
            .is_some()
        );
        assert!(protected_system_reason(Path::new(r"C:\Windows\WinSxS")).is_some());
        assert!(protected_system_reason(Path::new(r"C:\pagefile.sys")).is_some());
        assert!(protected_system_reason(Path::new(r"C:\Users\yaser")).is_some());
        assert!(protected_system_reason(Path::new(r"C:\Users\yaser\Saved Games")).is_some());

        assert!(protected_system_reason(Path::new(r"C:\NVIDIA")).is_none());
        assert!(protected_system_reason(Path::new(r"C:\Windows\Temp")).is_none());
    }

    #[test]
    fn detects_unused_steam_games_linked_saves_and_uninstalled_app_orphans() {
        let now = 1_800_000_000_i64;
        let old_ts = now - 300 * 86_400; // 300 days ago
        let mut tree = ScanTree::new(PathBuf::from(r"C:\"), ScanStats::default());

        // Unused Steam game: EldenRing (20 GB, untouched 300d)
        let sl = tree.add_node(0, make_dir("SteamLibrary", now));
        let sa = tree.add_node(sl, make_dir("steamapps", now));
        let cm = tree.add_node(sa, make_dir("common", now));
        let er = tree.add_node(cm, make_dir("EldenRing", old_ts));
        tree.add_node(er, make_file("data0.bdt", 20 * 1024 * 1024 * 1024, old_ts));

        // Linked save folder in AppData\Roaming\EldenRing + Orphaned uninstalled app in AppData\Local\OldUninstalledApp
        let users = tree.add_node(0, make_dir("Users", now));
        let yaser = tree.add_node(users, make_dir("yaser", now));
        let appdata = tree.add_node(yaser, make_dir("AppData", now));
        let roaming = tree.add_node(appdata, make_dir("Roaming", now));
        let er_save = tree.add_node(roaming, make_dir("EldenRing", old_ts));
        tree.add_node(er_save, make_file("ER0000.sl2", 40 * 1024 * 1024, old_ts));

        let local = tree.add_node(appdata, make_dir("Local", now));
        let orphan = tree.add_node(local, make_dir("OldUninstalledApp", old_ts));
        tree.add_node(orphan, make_file("stale.dat", 320 * 1024 * 1024, old_ts));

        tree.recompute_aggregates();

        let fake_installed = InstalledAppsIndex::from_apps(vec![InstalledAppInfo {
            display_name: "Steam".into(),
            publisher: "Valve".into(),
            install_location: r"C:\Program Files (x86)\Steam".into(),
        }]);

        let report = run_local_audit_with_apps(&tree, 180, false, now, &fake_installed);

        // Verify unused Steam game is detected AND cross-linked to AppData\Roaming\EldenRing!
        let game = report
            .findings
            .iter()
            .find(|f| f.category == FindingCategory::GameMedia && f.title.contains("EldenRing"))
            .expect("expected unused EldenRing Steam game finding");
        assert!(
            game.related_paths
                .iter()
                .any(|p| p.contains(r"AppData\Roaming\EldenRing")),
            "expected linked EldenRing save folder, got: {:?}",
            game.related_paths
        );

        // Verify orphaned uninstalled app is detected!
        assert!(report.findings.iter().any(|f| {
            f.category == FindingCategory::OrphanLeftover && f.title.contains("OldUninstalledApp")
        }));
    }
}
