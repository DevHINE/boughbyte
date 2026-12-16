use crate::model::{NodeId, ScanTree, format_timestamp};
use serde::Serialize;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

/// Exports the subtree rooted at `branch_root` (pass `tree.root` for the entire scan) to a UTF-8 CSV file.
pub fn export_csv(tree: &ScanTree, branch_root: NodeId, output: &Path) -> Result<(), String> {
    let file = File::create(output).map_err(|e| format!("Failed to create CSV file: {e}"))?;
    let mut writer = BufWriter::new(file);

    writeln!(
        writer,
        "Path,Name,Type,Size,Allocated,PercentOfParent,Files,Folders,LastModified,Attributes"
    )
    .map_err(|e| format!("Failed writing CSV header: {e}"))?;

    let mut stack = vec![branch_root];
    while let Some(id) = stack.pop() {
        let Some(node) = tree.get(id) else {
            continue;
        };
        let path_str = tree.full_path(id).to_string_lossy().to_string();
        let kind = if node.is_dir { "Folder" } else { "File" };
        let pct = tree.percent_of_parent(id, true);
        let modified = format_timestamp(node.modified);
        let attrs = node.attributes_string();

        writeln!(
            writer,
            "{},{},{},{},{},{:.2},{},{},{},{}",
            csv_escape(&path_str),
            csv_escape(&node.name),
            kind,
            node.size,
            node.allocated,
            pct,
            node.file_count,
            node.folder_count,
            csv_escape(&modified),
            csv_escape(&attrs),
        )
        .map_err(|e| format!("Failed writing CSV row: {e}"))?;

        for &child in node.children.iter().rev() {
            stack.push(child);
        }
    }

    writer
        .flush()
        .map_err(|e| format!("Failed flushing CSV file: {e}"))
}

#[derive(Serialize)]
struct JsonExportNode {
    path: String,
    name: String,
    is_dir: bool,
    size: u64,
    allocated: u64,
    percent_of_parent: f32,
    file_count: u64,
    folder_count: u64,
    modified: i64,
    attributes: String,
    children: Vec<JsonExportNode>,
}

/// Exports the subtree rooted at `branch_root` to a structured pretty-printed JSON file.
pub fn export_json(tree: &ScanTree, branch_root: NodeId, output: &Path) -> Result<(), String> {
    let root_obj = build_json_node(tree, branch_root, 0)
        .ok_or_else(|| "Invalid branch root node id".to_string())?;
    let file = File::create(output).map_err(|e| format!("Failed to create JSON file: {e}"))?;
    let writer = BufWriter::new(file);
    serde_json::to_writer_pretty(writer, &root_obj)
        .map_err(|e| format!("Failed writing JSON file: {e}"))
}

fn build_json_node(tree: &ScanTree, id: NodeId, depth: usize) -> Option<JsonExportNode> {
    if depth > 256 {
        return None;
    }
    let node = tree.get(id)?;
    let children = node
        .children
        .iter()
        .filter_map(|&cid| build_json_node(tree, cid, depth + 1))
        .collect();

    Some(JsonExportNode {
        path: tree.full_path(id).to_string_lossy().to_string(),
        name: node.name.clone(),
        is_dir: node.is_dir,
        size: node.size,
        allocated: node.allocated,
        percent_of_parent: tree.percent_of_parent(id, true),
        file_count: node.file_count,
        folder_count: node.folder_count,
        modified: node.modified,
        attributes: node.attributes_string(),
        children,
    })
}

fn csv_escape(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}
