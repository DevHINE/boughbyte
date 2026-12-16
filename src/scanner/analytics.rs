use crate::model::{
    AGE_BUCKET_LABELS, AgeBucketStat, ExtensionStat, NodeId, ScanAnalytics, ScanTree, TopFileEntry,
};
use chrono::Utc;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

const TOP_FILES_LIMIT: usize = 100;

/// Computes Extensions breakdown, Top 100 Largest Files, and 7-bucket File Ages in a single O(N) pass.
pub fn compute_analytics(tree: &ScanTree) -> ScanAnalytics {
    compute_analytics_at(tree, Utc::now().timestamp())
}

pub(crate) fn compute_analytics_at(tree: &ScanTree, now_secs: i64) -> ScanAnalytics {
    let mut ext_map: HashMap<String, (u64, u64, u64)> = HashMap::with_capacity(256);
    // Min-heap of (allocated, size, node_id) bounded to TOP_FILES_LIMIT.
    let mut top_heap: BinaryHeap<Reverse<(u64, u64, NodeId)>> =
        BinaryHeap::with_capacity(TOP_FILES_LIMIT + 1);
    let mut age_sizes = [0u64; 7];
    let mut age_allocs = [0u64; 7];
    let mut age_counts = [0u64; 7];

    let mut total_file_alloc = 0u64;
    let mut total_file_size = 0u64;

    for node in &tree.nodes {
        if node.is_dir {
            continue;
        }
        // Skip detached nodes (e.g. removed after recycle)
        if node.parent.is_none() && node.id != tree.root {
            continue;
        }

        total_file_alloc = total_file_alloc.saturating_add(node.allocated);
        total_file_size = total_file_size.saturating_add(node.size);

        // 1. Extension aggregation
        let ext_raw = node.extension();
        let ext_key = if ext_raw.is_empty() {
            "(no ext)".to_string()
        } else {
            format!(".{ext_raw}")
        };
        let entry = ext_map.entry(ext_key).or_insert((0, 0, 0));
        entry.0 = entry.0.saturating_add(node.size);
        entry.1 = entry.1.saturating_add(node.allocated);
        entry.2 = entry.2.saturating_add(1);

        // 2. Top 100 files (rank primarily by allocated, tie-break by logical size)
        let key = (node.allocated, node.size, node.id);
        if top_heap.len() < TOP_FILES_LIMIT {
            top_heap.push(Reverse(key));
        } else if let Some(&Reverse(min_key)) = top_heap.peek()
            && key > min_key
        {
            top_heap.pop();
            top_heap.push(Reverse(key));
        }

        // 3. Age bucket
        let bucket = age_bucket_index(now_secs, node.modified);
        age_sizes[bucket] = age_sizes[bucket].saturating_add(node.size);
        age_allocs[bucket] = age_allocs[bucket].saturating_add(node.allocated);
        age_counts[bucket] = age_counts[bucket].saturating_add(1);
    }

    let denom = if total_file_alloc > 0 {
        total_file_alloc as f64
    } else {
        total_file_size.max(1) as f64
    };

    let mut extensions: Vec<ExtensionStat> = ext_map
        .into_iter()
        .map(|(extension, (size, allocated, file_count))| {
            let num = if total_file_alloc > 0 {
                allocated as f64
            } else {
                size as f64
            };
            ExtensionStat {
                extension,
                size,
                allocated,
                file_count,
                percent: ((num / denom) * 100.0).clamp(0.0, 100.0) as f32,
            }
        })
        .collect();

    extensions.sort_unstable_by(|a, b| {
        b.allocated
            .cmp(&a.allocated)
            .then_with(|| b.size.cmp(&a.size))
            .then_with(|| a.extension.cmp(&b.extension))
    });

    let mut top_ids: Vec<(u64, u64, NodeId)> = top_heap.into_iter().map(|Reverse(k)| k).collect();
    top_ids.sort_unstable_by(|a, b| b.cmp(a));

    let top_files: Vec<TopFileEntry> = top_ids
        .into_iter()
        .filter_map(|(_, _, nid)| {
            let node = tree.get(nid)?;
            Some(TopFileEntry {
                node_id: nid,
                name: node.name.clone(),
                full_path: tree.full_path(nid),
                size: node.size,
                allocated: node.allocated,
                modified: node.modified,
            })
        })
        .collect();

    let age_buckets = std::array::from_fn(|i| {
        let num = if total_file_alloc > 0 {
            age_allocs[i] as f64
        } else {
            age_sizes[i] as f64
        };
        AgeBucketStat {
            label: AGE_BUCKET_LABELS[i].to_string(),
            size: age_sizes[i],
            allocated: age_allocs[i],
            file_count: age_counts[i],
            percent: if age_counts[i] == 0 {
                0.0
            } else {
                ((num / denom) * 100.0).clamp(0.0, 100.0) as f32
            },
        }
    });

    ScanAnalytics {
        extensions,
        top_files,
        age_buckets,
    }
}

/// Maps a file's modified timestamp into one of 7 age buckets:
/// 0: <1d, 1: 1-7d, 2: 7-30d, 3: 30-180d, 4: 6-12m, 5: 1-3y, 6: >3y
pub(crate) fn age_bucket_index(now_secs: i64, modified_secs: i64) -> usize {
    if modified_secs <= 0 {
        return 6;
    }
    let age_secs = (now_secs - modified_secs).max(0);
    const DAY: i64 = 86_400;
    if age_secs < DAY {
        0
    } else if age_secs < 7 * DAY {
        1
    } else if age_secs < 30 * DAY {
        2
    } else if age_secs < 180 * DAY {
        3
    } else if age_secs < 365 * DAY {
        4
    } else if age_secs < 3 * 365 * DAY {
        5
    } else {
        6
    }
}
