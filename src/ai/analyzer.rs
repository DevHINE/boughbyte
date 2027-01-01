use crate::ai::{
    AiLanguage, AuditFinding, FindingCategory, FindingSource, PathPrivacyMap, SafetyLevel,
    SmartAuditReport,
};
use crate::model::{NodeId, ScanTree, SizeUnit, format_bytes, format_count};
use chrono::Utc;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

const MIN_FINDING_BYTES: u64 = 10 * 1024 * 1024; // 10 MB minimum for automatic clutter cards
const MIN_UNUSED_ITEM_BYTES: u64 = 150 * 1024 * 1024; // 150 MB for dormant/unused highlights

/// Hard-coded Safety Guardrail: returns a warning reason if `path` is a critical Windows / OS /
/// active driver / root directory that MUST NEVER be marked as safe to manually delete, even if
/// an external AI model suggests it.
pub fn protected_system_reason(path: &Path) -> Option<&'static str> {
    let raw = path.to_string_lossy();
    let norm = normalize_win_path_lower(&raw);
    if norm.is_empty() || norm == "this pc" {
        return Some("Virtual or root system container cannot be deleted.");
    }

    // Drive roots like `c:` or `c:\`
    if norm.len() <= 3 && norm.as_bytes().get(1) == Some(&b':') {
        return Some("Drive root cannot be deleted.");
    }

    let without_drive = strip_drive_prefix(&norm);
    let trimmed = without_drive.trim_matches('\\');

    // Exact critical top-level directories and files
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

    // Anything inside critical Windows core trees
    if trimmed.starts_with("windows\\system32\\")
        || trimmed.starts_with("windows\\syswow64\\")
        || trimmed.starts_with("windows\\winsxs\\")
        || trimmed.starts_with("windows\\boot\\")
        || trimmed.starts_with("windows\\servicing\\")
        || trimmed.starts_with("windows\\installer\\")
        || trimmed.starts_with("system volume information\\")
        || trimmed.starts_with("recovery\\")
    {
        // Exception: allow Windows\System32\spool\PRINTERS? Better safe than sorry — protect all of System32!
        return Some(
            "Protected Windows system/driver path — use official Windows tools (Disk Cleanup / pnputil / DISM) instead of deleting manually.",
        );
    }

    // User profile roots (`users\<name>`, `users\<name>\appdata`, `users\<name>\appdata\roaming`, `users\<name>\appdata\local`)
    if let Some(after_users) = trimmed.strip_prefix("users\\") {
        let segs: Vec<&str> = after_users.split('\\').filter(|s| !s.is_empty()).collect();
        if segs.len() <= 1 {
            return Some("Windows user profile root directory cannot be deleted.");
        }
        if segs.len() == 2
            && matches!(
                segs[1],
                "appdata" | "desktop" | "documents" | "downloads" | "pictures" | "videos" | "music"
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

/// Runs a blazing-fast local heuristic intelligence scan over `ScanTree` (< 150ms even on 1M nodes)
/// to immediately detect safe caches, driver leftovers, old unused large items, build artifacts,
/// and protected Windows driver/system notes — works 100% offline with zero API key.
pub fn run_local_audit(
    tree: &ScanTree,
    unused_days_threshold: u32,
    language: AiLanguage,
) -> SmartAuditReport {
    run_local_audit_at(
        tree,
        unused_days_threshold,
        language,
        Utc::now().timestamp(),
    )
}

pub(crate) fn run_local_audit_at(
    tree: &ScanTree,
    unused_days_threshold: u32,
    language: AiLanguage,
    now_secs: i64,
) -> SmartAuditReport {
    let is_ar = language == AiLanguage::Arabic;
    let mut findings: Vec<AuditFinding> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();

    // Pre-collect active node paths via DFS so we avoid repeated `full_path` climbs and skip subtrees
    // already captured by a parent finding (e.g., if `C:\NVIDIA` is flagged, don't duplicate subfolders).
    let mut stack: Vec<(NodeId, PathBuf, usize)> = Vec::with_capacity(512);
    stack.push((tree.root, tree.root_path.clone(), 0));

    let mut unused_candidates: Vec<(NodeId, PathBuf, u64, u64, u64, u32, bool)> = Vec::new();

    while let Some((id, path, depth)) = stack.pop() {
        let Some(node) = tree.get(id) else {
            continue;
        };
        if node.parent.is_none() && id != tree.root {
            continue;
        }
        let alloc = node.allocated.max(node.size);

        // Skip tiny branches early for speed
        if id != tree.root && alloc < MIN_FINDING_BYTES {
            continue;
        }

        let norm = normalize_win_path_lower(&path.to_string_lossy());
        let rel = strip_drive_prefix(&norm).trim_matches('\\').to_string();
        let days_old = days_since(now_secs, node.modified);

        // 1. Check known Windows / Driver / App / Dev cleanup rules
        let mut captured_whole_subtree = false;
        if id != tree.root
            && let Some(rule_hit) =
                match_known_pattern(&rel, node.is_dir, &node.name, alloc, days_old, is_ar)
        {
            if seen_paths.insert(norm.clone()) {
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
                    action_hint: rule_hit.action_hint,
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

        // 2. Collect dormant / unused large items (untouched >= threshold days)
        if id != tree.root
            && alloc >= MIN_UNUSED_ITEM_BYTES
            && let Some(days) = days_old
            && days >= unused_days_threshold
            && protected_system_reason(&path).is_none()
            && !rel.starts_with("windows\\")
            && !is_root_container_dir(&rel)
        {
            // Prefer leaf files or compact self-contained folders (depth >= 2)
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

    // Rank dormant/unused items by allocated size, deduplicating nested ancestors/descendants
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
        // Skip if a parent or child is already in unused or known findings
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
        let age_str = format_age_human(days, is_ar);
        let (title, reason, hint) = if is_ar {
            let kind = if is_dir { "مجلد" } else { "ملف" };
            (
                format!("{name} (غير مستخدم منذ {age_str})"),
                if is_installer_or_archive {
                    format!(
                        "{kind} أرشيف/مثبّت قديم لم يُعدّل منذ {age_str}. غالباً نسخة تثبيت منسية ويمكن حذفها بأمان بعد التأكد أنك لا تحتاجها."
                    )
                } else {
                    format!(
                        "{kind} كبير لم يتم تعديله منذ {age_str}. راجعه للتأكد إذا كنت لا تزال تحتاجه أو انقله لقرص خارجي."
                    )
                },
                "راجع المحتوى ثم احذف لسلة المحذوفات أو اسأل الـ AI عنه".to_string(),
            )
        } else {
            let kind = if is_dir { "Folder" } else { "File" };
            (
                format!("{name} (Unused for {age_str})"),
                if is_installer_or_archive {
                    format!(
                        "Old installer/archive untouched for {age_str}. Often left behind after setup or extraction."
                    )
                } else {
                    format!(
                        "Large {kind} not modified for {age_str}. Review whether you still need it or archive it externally."
                    )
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
            action_hint: hint,
            source: FindingSource::LocalHeuristic,
            selected_for_clean: false,
        };
        apply_safety_guardrail(&mut finding);
        findings.push(finding);
        added_unused += 1;
    }

    // Sort: Safe first, then Caution, then Protected; within each group largest allocated first.
    findings.sort_by(|a, b| {
        a.safety
            .cmp(&b.safety)
            .then_with(|| b.allocated.cmp(&a.allocated))
    });

    SmartAuditReport {
        findings,
        ai_summary: None,
        ai_model_used: None,
        generated_at_secs: now_secs,
        scanned_target_label: tree.root_path.to_string_lossy().to_string(),
    }
}

struct RuleHit {
    title: String,
    category: FindingCategory,
    safety: SafetyLevel,
    reason: String,
    action_hint: String,
    consume_subtree: bool,
}

fn match_known_pattern(
    rel: &str,
    is_dir: bool,
    name: &str,
    alloc: u64,
    days_old: Option<u32>,
    is_ar: bool,
) -> Option<RuleHit> {
    let lower_name = name.to_ascii_lowercase();

    // ── 1. GPU & Hardware Driver Extracted Installers (Safe!) ──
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
        )
    {
        return Some(RuleHit {
            title: if is_ar {
                format!("بقايا تثبيت درايفرات ({name})")
            } else {
                format!("Extracted Driver Installer ({name})")
            },
            category: FindingCategory::DriverLeftover,
            safety: SafetyLevel::Safe,
            reason: if is_ar {
                "ملفات فك ضغط مؤقتة لتعريفات كرت الشاشة/الجهاز بعد انتهاء التثبيت. التعريف المثبت فعلياً موجود داخل Windows DriverStore وحذف هذه البقايا لا يؤثر على عمل الجهاز نهائياً.".to_string()
            } else {
                "Unpacked GPU/hardware driver setup leftovers kept after installation. Active drivers live inside Windows DriverStore, so deleting these installer caches will not affect your hardware.".to_string()
            },
            action_hint: if is_ar {
                "آمن للحذف بالكامل".to_string()
            } else {
                "Safe to move to Recycle Bin".to_string()
            },
            consume_subtree: true,
        });
    }

    // ── 2. Active Windows DriverStore (Protected informational note if huge > 2 GB!) ──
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
                "يحتوي على جميع تعريفات الجهاز النشطة والنسخ القديمة منها. لا تحذفه يدوياً أبداً! لتنظيف التعريفات القديمة بأمان استخدم أداة Disk Cleanup (Device driver packages) أو DriverStore Explorer / pnputil.".to_string()
            } else {
                "Stores active and older Windows driver packages. NEVER delete manually — use Windows Disk Cleanup ('Device driver packages') or pnputil to prune old GPU driver versions safely.".to_string()
            },
            action_hint: if is_ar {
                "لا تحذف يدوياً — نظّفه بأداة ويندوز الرسمية".to_string()
            } else {
                "Protected — prune old versions via Disk Cleanup or pnputil".to_string()
            },
            consume_subtree: true,
        });
    }

    // ── 3. Windows.old / Upgrade Leftovers ──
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
                "نسخة احتياطية من إصدار ويندوز السابق للرجوع إليه بعد التحديث. إذا كان جهازك يعمل بشكل ممتاز يمكنك التخلص منها (يفضل عبر Disk Cleanup -> Previous Windows installations).".to_string()
            } else {
                "Backup of a previous Windows version used only for rollback. If Windows is running smoothly, this can be reclaimed (best removed via Windows Storage Sense / Disk Cleanup).".to_string()
            },
            action_hint: if is_ar {
                "تخلص منها عبر Disk Cleanup أو سلة المحذوفات".to_string()
            } else {
                "Safe if you don't need Windows rollback".to_string()
            },
            consume_subtree: true,
        });
    }

    // ── 4. Windows Temp, Update Downloads, Crash Dumps, WER ──
    if is_dir
        && (rel == "windows\\temp"
            || rel == "windows\\softwaredistribution\\download"
            || rel == "windows\\minidump"
            || rel == "windows\\livekernelreports"
            || rel == "programdata\\microsoft\\windows\\wer"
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
                "ملفات مؤقتة أو تقارير أعطال أو كاش رسوميات (Shaders) يعيد ويندوز وكرت الشاشة بناءها تلقائياً عند الحاجة. حذفها آمن تماماً.".to_string()
            } else {
                "Temporary files, crash dumps, or regenerable GPU shader/Windows Update caches. Windows and apps automatically recreate what they need.".to_string()
            },
            action_hint: if is_ar {
                "آمن للحذف (قد تُتخطى بعض الملفات المفتوحة حالياً)".to_string()
            } else {
                "Safe to clean (in-use files are skipped automatically)".to_string()
            },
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
                "لقطة ذاكرة ضخمة أُنشئت عند حدوث شاشة زرقاء (BSOD) سابقة للتشخيص فقط. لا يحتاجها النظام للعمل وحذفها آمن تماماً.".to_string()
            } else {
                "Full RAM dump created after a past Blue Screen crash for debugging only. Completely safe to delete.".to_string()
            },
            action_hint: if is_ar {
                "آمن للحذف بالكامل".to_string()
            } else {
                "Safe to delete".to_string()
            },
            consume_subtree: true,
        });
    }

    // ── 5. Browser & Electron App Caches (Chrome, Edge, Brave, Discord, Spotify, VS Code, Teams) ──
    if is_dir
        && (rel.ends_with("\\cache\\cache_data")
            || rel.ends_with("\\code cache")
            || rel.ends_with("\\gpucache")
            || rel.ends_with("\\service worker\\cachestorage")
            || rel.ends_with("\\discord\\cache")
            || rel.ends_with("\\spotify\\data")
            || rel.ends_with("\\mozilla\\firefox\\profiles") && false)
    {
        return Some(RuleHit {
            title: if is_ar {
                format!("كاش متصفح / تطبيق ({name})")
            } else {
                format!("Browser / App Cache ({name})")
            },
            category: FindingCategory::TempCache,
            safety: SafetyLevel::Safe,
            reason: if is_ar {
                "ملفات تخزين مؤقت للصور والصفحات يعيد التطبيق تحميلها تلقائياً بدون فقدان بيانات تسجيل الدخول أو الإعدادات.".to_string()
            } else {
                "Cached web assets and compiled scripts. Rebuilt automatically on next launch without removing logins or settings.".to_string()
            },
            action_hint: if is_ar {
                "آمن للحذف".to_string()
            } else {
                "Safe to recycle".to_string()
            },
            consume_subtree: true,
        });
    }

    // ── 6. Package Manager & Developer Caches (Safe!) ──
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
                format!("Package Manager Cache ({name})")
            },
            category: FindingCategory::BuildArtifact,
            safety: SafetyLevel::Safe,
            reason: if is_ar {
                "نسخ مخبأة من مكتبات البرمجة يتم تنزيلها مجدداً تلقائياً عند بناء أي مشروع. حذفها آمن تماماً.".to_string()
            } else {
                "Cached developer packages that package managers re-download automatically on demand. Completely safe to clear.".to_string()
            },
            action_hint: if is_ar {
                "آمن للحذف".to_string()
            } else {
                "Safe to clear".to_string()
            },
            consume_subtree: true,
        });
    }

    // ── 7. Stale Build Artifacts (`node_modules`, Rust `target`) ──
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
                        "مجلد مكتبات/بناء برمجي قابل لإعادة التوليد بأمر واحد (npm install / cargo build). آخر تعديل: {age_note}."
                    )
                } else {
                    format!(
                        "Regenerable build/dependency folder (rebuilt via npm install / cargo build). Last modified: {age_note}."
                    )
                },
                action_hint: if is_ar {
                    "قابل لإعادة البناء — آمن للحذف للمشاريع المتوقفة".to_string()
                } else {
                    "Regenerable — safe to delete for inactive projects".to_string()
                },
                consume_subtree: true,
            });
        }
    }

    // ── 8. Steam / Game Launcher Caches ──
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
                "ملفات تحميل مؤقتة أو كاش شيدرز لمنصة Steam، يعيد Steam بناءها تلقائياً بدون حذف الألعاب أو التخزينات.".to_string()
            } else {
                "Temporary Steam download staging or shader cache. Rebuilt automatically without affecting installed games or saves.".to_string()
            },
            action_hint: if is_ar {
                "آمن للحذف (أغلق Steam أولاً)".to_string()
            } else {
                "Safe to clear (close Steam first)".to_string()
            },
            consume_subtree: true,
        });
    }

    // ── 9. Hibernation / Pagefile Informational Note (Protected!) ──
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
                    "ملف السبات (Hibernation) لويندوز. لا تحذفه يدوياً؛ لتعطيله وتوفير مساحته بأمان نفّذ كمسؤول: powercfg /h off".to_string()
                } else {
                    "ملف الذاكرة الافتراضية لويندوز (Virtual Memory). ضروري لاستقرار النظام ولا يجوز حذفه يدوياً.".to_string()
                }
            } else if rel == "hiberfil.sys" {
                "Windows Hibernation file. Never delete manually; if you don't use Hibernate, run `powercfg /h off` as Admin to reclaim it cleanly.".to_string()
            } else {
                "Windows Virtual Memory paging file. Required for OS stability — never delete manually.".to_string()
            },
            action_hint: if rel == "hiberfil.sys" {
                "Run `powercfg /h off` in Admin Terminal if unneeded".to_string()
            } else {
                "Protected OS file — keep".to_string()
            },
            consume_subtree: true,
        });
    }

    None
}

/// Builds a compact, high-signal, privacy-aware full-device Disk Intelligence Dossier (~2.5k–3.5k tokens)
/// summarizing the ENTIRE scanned drive/PC so external free AI models can understand folders,
/// drivers, installed apps, dormant files, and space hogs accurately.
pub fn build_ai_disk_dossier(
    tree: &ScanTree,
    local_report: &SmartAuditReport,
    privacy: &PathPrivacyMap,
    unused_days_threshold: u32,
) -> String {
    let now = Utc::now().timestamp();
    let root = tree.root_node();
    let mut out = String::with_capacity(8192);

    out.push_str("=== BOUGHBYTE WINDOWS DISK SNAPSHOT ===\n");
    out.push_str(&format!(
        "Target: {}\nTotal Scanned Allocated: {} (Logical: {}) | Files: {} | Folders: {}\n",
        privacy.redact(&tree.root_path.to_string_lossy()),
        format_bytes(root.allocated, SizeUnit::Auto),
        format_bytes(root.size, SizeUnit::Auto),
        format_count(root.file_count),
        format_count(root.folder_count),
    ));
    if tree.stats.drive_total_bytes > 0 {
        out.push_str(&format!(
            "Drive Capacity: {} | Free Space: {} | FS: {}\n",
            format_bytes(tree.stats.drive_total_bytes, SizeUnit::Auto),
            format_bytes(tree.stats.drive_free_bytes, SizeUnit::Auto),
            tree.stats.fs_name
        ));
    }

    // Collect notable directories across depth 1..=4, driver-related dirs, AppData dirs, and dormant items.
    let mut heavy_dirs: Vec<(String, u64, u64, Option<u32>, usize)> = Vec::new();
    let mut driver_related: Vec<(String, u64, u64, Option<u32>)> = Vec::new();
    let mut appdata_heavy: Vec<(String, u64, Option<u32>)> = Vec::new();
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
        let lower = path_str.to_ascii_lowercase();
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
            if depth <= 5
                && (lower.contains("driver")
                    || lower.contains("\\nvidia")
                    || lower.contains("\\amd")
                    || lower.contains("\\intel")
                    || lower.contains("\\realtek")
                    || lower.contains("\\swsetup"))
            {
                driver_related.push((privacy.redact(&path_str), alloc, node.file_count, days));
            }
            if lower.contains("\\appdata\\")
                && (3..=6).contains(&depth)
                && alloc >= 80 * 1024 * 1024
            {
                appdata_heavy.push((privacy.redact(&path_str), alloc, days));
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

    heavy_dirs.sort_unstable_by_key(|a| std::cmp::Reverse(a.1));
    out.push_str("\n--- TOP LARGEST FOLDERS (Depth 1-4) ---\n");
    for (p, alloc, files, days, _) in heavy_dirs.iter().take(42) {
        let age = days.map(|d| format!("{d}d")).unwrap_or_else(|| "?".into());
        out.push_str(&format!(
            "- {p} | {} | {} files | age {age}\n",
            format_bytes(*alloc, SizeUnit::Auto),
            format_count(*files)
        ));
    }

    if !driver_related.is_empty() {
        driver_related.sort_unstable_by_key(|a| std::cmp::Reverse(a.1));
        out.push_str("\n--- DRIVER & HARDWARE RELATED FOLDERS ---\n");
        for (p, alloc, files, days) in driver_related.iter().take(18) {
            let age = days.map(|d| format!("{d}d")).unwrap_or_else(|| "?".into());
            out.push_str(&format!(
                "- {p} | {} | {} files | age {age}\n",
                format_bytes(*alloc, SizeUnit::Auto),
                format_count(*files)
            ));
        }
    }

    if !appdata_heavy.is_empty() {
        appdata_heavy.sort_unstable_by_key(|a| std::cmp::Reverse(a.1));
        out.push_str("\n--- HEAVY APPDATA FOLDERS ---\n");
        for (p, alloc, days) in appdata_heavy.iter().take(20) {
            let age = days.map(|d| format!("{d}d")).unwrap_or_else(|| "?".into());
            out.push_str(&format!(
                "- {p} | {} | age {age}\n",
                format_bytes(*alloc, SizeUnit::Auto)
            ));
        }
    }

    if !tree.analytics.top_files.is_empty() {
        out.push_str("\n--- TOP LARGEST FILES ---\n");
        for f in tree.analytics.top_files.iter().take(25) {
            let p = privacy.redact(&f.full_path.to_string_lossy());
            let age = days_since(now, f.modified)
                .map(|d| format!("{d}d"))
                .unwrap_or_else(|| "?".into());
            out.push_str(&format!(
                "- {p} | {} | age {age}\n",
                format_bytes(f.allocated.max(f.size), SizeUnit::Auto)
            ));
        }
    }

    if !dormant_items.is_empty() {
        dormant_items.sort_unstable_by_key(|a| std::cmp::Reverse(a.1));
        out.push_str(&format!(
            "\n--- OLD / UNUSED LARGE ITEMS (>= {unused_days_threshold} days) ---\n"
        ));
        for (p, alloc, days, is_dir) in dormant_items.iter().take(20) {
            let kind = if *is_dir { "DIR" } else { "FILE" };
            out.push_str(&format!(
                "- [{kind}] {p} | {} | untouched {days}d\n",
                format_bytes(*alloc, SizeUnit::Auto)
            ));
        }
    }

    if !tree.analytics.extensions.is_empty() {
        out.push_str("\n--- TOP FILE EXTENSIONS ---\n");
        for ext in tree.analytics.extensions.iter().take(12) {
            out.push_str(&format!(
                "{}: {} ({:.1}%, {} files); ",
                ext.extension,
                format_bytes(ext.allocated.max(ext.size), SizeUnit::Auto),
                ext.percent,
                format_count(ext.file_count)
            ));
        }
        out.push('\n');
    }

    if !local_report.findings.is_empty() {
        out.push_str("\n--- ALREADY DETECTED BY LOCAL RULES (focus AI on deeper/unrecognized items too) ---\n");
        for f in local_report.findings.iter().take(12) {
            out.push_str(&format!(
                "- [{}] {} ({})\n",
                f.safety.label(),
                privacy.redact(&f.path.to_string_lossy()),
                format_bytes(f.allocated, SizeUnit::Auto)
            ));
        }
    }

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
    pub top_children_summary: Vec<(String, u64, bool)>,
}

pub fn build_item_inspect_context(
    tree: &ScanTree,
    node_id: NodeId,
    language: AiLanguage,
) -> Option<ItemInspectContext> {
    let node = tree.get(node_id)?;
    let path = tree.full_path(node_id);
    let now = Utc::now().timestamp();
    let days_old = days_since(now, node.modified);
    let protected_warning = protected_system_reason(&path).map(str::to_string);

    let norm = normalize_win_path_lower(&path.to_string_lossy());
    let rel = strip_drive_prefix(&norm).trim_matches('\\').to_string();
    let is_ar = language == AiLanguage::Arabic;
    let local_hint = match_known_pattern(
        &rel,
        node.is_dir,
        &node.name,
        node.allocated.max(node.size),
        days_old,
        is_ar,
    )
    .map(|h| format!("[{}] {}: {}", h.safety.label(), h.title, h.reason));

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
        top_children_summary: children,
    })
}

pub fn format_item_prompt_context(ctx: &ItemInspectContext, privacy: &PathPrivacyMap) -> String {
    let mut s = String::with_capacity(1024);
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
        assert!(protected_system_reason(Path::new(r"C:\Users\yaser\AppData\Local")).is_some());

        // Safe cleanup locations must NOT be blocked
        assert!(protected_system_reason(Path::new(r"C:\NVIDIA")).is_none());
        assert!(protected_system_reason(Path::new(r"C:\Windows\Temp")).is_none());
        assert!(protected_system_reason(Path::new(r"C:\Users\yaser\AppData\Local\Temp")).is_none());
        assert!(protected_system_reason(Path::new(r"C:\Users\yaser\Downloads\old.iso")).is_none());
    }

    #[test]
    fn local_audit_detects_driver_leftovers_temp_and_old_unused_files() {
        let now = 1_800_000_000_i64;
        let old_ts = now - 400 * 86_400; // 400 days ago
        let mut tree = ScanTree::new(PathBuf::from(r"C:\"), ScanStats::default());

        // Extracted GPU driver leftover
        let nv = tree.add_node(0, make_dir("NVIDIA", now - 20 * 86_400));
        tree.add_node(
            nv,
            make_file("setup.bin", 900 * 1024 * 1024, now - 20 * 86_400),
        );

        // Windows\Temp
        let win = tree.add_node(0, make_dir("Windows", now));
        let wtemp = tree.add_node(win, make_dir("Temp", now));
        tree.add_node(
            wtemp,
            make_file("junk.tmp", 350 * 1024 * 1024, now - 5 * 86_400),
        );

        // Old unused ISO in Downloads
        let users = tree.add_node(0, make_dir("Users", now));
        let yaser = tree.add_node(users, make_dir("yaser", now));
        let dl = tree.add_node(yaser, make_dir("Downloads", now));
        tree.add_node(
            dl,
            make_file("ubuntu-old.iso", 4 * 1024 * 1024 * 1024, old_ts),
        );

        tree.recompute_aggregates();

        let report = run_local_audit_at(&tree, 180, AiLanguage::English, now);
        assert!(report.findings.iter().any(|f| {
            f.category == FindingCategory::DriverLeftover
                && f.safety == SafetyLevel::Safe
                && f.path == Path::new(r"C:\NVIDIA")
        }));
        assert!(report.findings.iter().any(|f| {
            f.category == FindingCategory::TempCache
                && f.safety == SafetyLevel::Safe
                && f.path == Path::new(r"C:\Windows\Temp")
        }));
        assert!(report.findings.iter().any(|f| {
            f.category == FindingCategory::InstallerArchive
                && f.safety == SafetyLevel::Caution
                && f.days_unused == Some(400)
        }));
        assert!(report.total_safe_bytes() >= 1_200 * 1024 * 1024);
    }

    #[test]
    fn safety_guardrail_overrides_ai_hallucination() {
        let mut bad_ai_finding = AuditFinding {
            id: "ai_1".into(),
            title: "System32".into(),
            path: PathBuf::from(r"C:\Windows\System32\drivers\nvlddmkm.sys"),
            node_id: Some(5),
            allocated: 50 * 1024 * 1024,
            size: 50 * 1024 * 1024,
            file_count: 1,
            days_unused: Some(300),
            category: FindingCategory::DriverLeftover,
            safety: SafetyLevel::Safe, // simulated unsafe AI hallucination!
            reason: "Old driver".into(),
            action_hint: "Delete".into(),
            source: FindingSource::AiModel,
            selected_for_clean: true,
        };
        apply_safety_guardrail(&mut bad_ai_finding);
        assert_eq!(bad_ai_finding.safety, SafetyLevel::DoNotDelete);
        assert!(!bad_ai_finding.selected_for_clean);
    }
}
