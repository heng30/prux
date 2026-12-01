//! patch 工具：把 unified diff 应用到多个文件。
//!
//! 与 `edit` 的分工：`edit` 做单文件精确替换，`patch` 做跨文件 / 远距离 hunk 的
//! 协调变更，并支持 `--- /dev/null` 新建、`+++ /dev/null` 删除。
//!
//! 单个文件失败只回滚该文件，其余文件照常写入（部分提交）；行尾风格与 BOM 沿用
//! 原文件，新建文件按 LF 写。

use crate::{
    core::tools::index::{ToolError, ToolResult, resolve_tool_path},
    utils::edit_diff,
};
use serde_json::json;

/// hunk 里的一行。
enum HunkLine {
    /// 上下文行（必须与文件当前内容逐字相同）
    Context(String),
    /// 新增行
    Add(String),
    /// 删除行（必须与文件当前内容逐字相同）
    Delete(String),
}

/// 一个 `@@ ... @@` 块。
struct Hunk {
    /// 旧文件里的起始行号（1-based；0 表示空文件）
    old_start: usize,
    /// hunk 内的行
    lines: Vec<HunkLine>,
}

/// 一个文件的补丁；两个路径字段同时为 `None` 不可能出现（解析时已保证）。
struct FilePatch {
    /// 原路径；`None` = 新建文件（`--- /dev/null`）
    old_path: Option<String>,
    /// 目标路径；`None` = 删除文件（`+++ /dev/null`）
    new_path: Option<String>,
    /// 该文件的全部 hunk
    hunks: Vec<Hunk>,
}

/// 单个文件的应用结果。
struct FileChange {
    /// `created` / `updated` / `deleted` / `error`
    change_type: &'static str,
    /// 展示用路径（相对 cwd）
    path: String,
    /// 是否已写盘
    applied: bool,
    /// 一行摘要（成功为 `updated <path> (+a -b)`，失败为原因）
    summary: String,
}

/// 应用 `patch`（相对路径基于 `cwd`），返回逐文件结果。
///
/// 解析失败、补丁为空、任何文件写入失败都体现在结果文本里而不是 `Err`：
/// 只有「补丁文本本身不可解析」才返回 `Err`，因为此时没有任何文件被动过。
pub async fn execute_patch(patch: &str, cwd: &str) -> Result<ToolResult, ToolError> {
    if patch.trim().is_empty() {
        return Err(ToolError("patch cannot be empty".to_string()));
    }
    let file_patches = parse_patch(patch).map_err(|e| ToolError(format!("patch failed: {e}")))?;

    let mut changes = Vec::with_capacity(file_patches.len());
    for file_patch in &file_patches {
        changes.push(apply_file_patch(cwd, file_patch));
    }

    let applied = changes.iter().filter(|c| c.applied).count();
    let failed = changes.len() - applied;
    let mut text = format!(
        "patch applied: {applied} of {} file(s) changed",
        changes.len()
    );
    for change in &changes {
        text.push_str(&format!("\n- {}", change.summary));
    }

    let files: Vec<serde_json::Value> = changes
        .iter()
        .map(|c| {
            json!({
                "path": c.path,
                "changeType": c.change_type,
                "applied": c.applied,
                "summary": c.summary,
            })
        })
        .collect();

    let mut result = ToolResult::text(text);
    if failed > 0 {
        result = result.with_error();
    }
    result.details = Some(json!({
        "filesChanged": applied,
        "filesApplied": applied,
        "filesFailed": failed,
        "files": files,
    }));
    Ok(result)
}

/// 从补丁文本里取出它要改的路径（`/dev/null` 除外），供 `/rollback` 在执行前拍快照。
pub fn patch_paths(patch: &str) -> Vec<String> {
    parse_patch(patch)
        .map(|file_patches| {
            file_patches
                .into_iter()
                .filter_map(|file_patch| file_patch.new_path.or(file_patch.old_path))
                .collect()
        })
        .unwrap_or_default()
}

/// 解析 unified diff；返回每个文件的补丁列表。
fn parse_patch(patch: &str) -> std::result::Result<Vec<FilePatch>, String> {
    let lines: Vec<&str> = patch.lines().collect();
    let mut file_patches = Vec::new();
    let mut i = 0usize;

    while i < lines.len() {
        let line = lines[i];
        if is_diff_metadata(line) {
            i += 1;
            continue;
        }

        let Some(old_line) = line.strip_prefix("--- ") else {
            let head: String = line.chars().take(30).collect();
            return Err(format!("patch format error: unexpected line '{head}'"));
        };
        let old_path = strip_diff_prefix(old_line);
        i += 1;

        let Some(new_line) = lines.get(i).and_then(|l| l.strip_prefix("+++ ")) else {
            return Err("patch format error: expected '+++ new_path' after '--- old_path'".into());
        };
        let new_path = strip_diff_prefix(new_line);
        i += 1;

        let hunks = parse_hunks(&lines, &mut i)?;
        file_patches.push(FilePatch {
            old_path: (old_path != "/dev/null").then(|| old_path.to_string()),
            new_path: (new_path != "/dev/null").then(|| new_path.to_string()),
            hunks,
        });
    }

    if file_patches.is_empty() {
        return Err("patch does not contain any file changes (no '---' lines found)".into());
    }
    Ok(file_patches)
}

/// `diff` / `index` / `mode` 之类的头部元信息行：直接跳过。
fn is_diff_metadata(line: &str) -> bool {
    line.is_empty()
        || line.starts_with('#')
        || line.starts_with("diff ")
        || line.starts_with("index ")
        || line.starts_with("old mode ")
        || line.starts_with("new mode ")
        || line.starts_with("new file mode ")
        || line.starts_with("deleted file mode ")
        || line.starts_with("rename ")
        || line.starts_with("similarity ")
        || line.starts_with("copy ")
}

/// 去掉 `a/` / `b/` 前缀与尾部时间戳（`--- a/x\t2024-01-01`）。
fn strip_diff_prefix(s: &str) -> &str {
    if s.starts_with("/dev/null") {
        return "/dev/null";
    }
    let trimmed = s.split('\t').next().unwrap_or(s);
    trimmed
        .strip_prefix("a/")
        .or_else(|| trimmed.strip_prefix("b/"))
        .unwrap_or(trimmed)
}

/// 从当前位置解析连续 hunk，直到遇到下一个文件头或补丁结束。
fn parse_hunks(lines: &[&str], i: &mut usize) -> std::result::Result<Vec<Hunk>, String> {
    let mut hunks = Vec::new();
    while *i < lines.len() {
        let line = lines[*i];
        if line.starts_with("--- ") || line.starts_with("diff ") {
            break;
        }
        if !line.starts_with("@@") {
            *i += 1;
            continue;
        }

        let old_start = parse_hunk_header(line)?;
        *i += 1;

        let mut hunk_lines = Vec::new();
        while *i < lines.len()
            && !lines[*i].starts_with("@@")
            && !lines[*i].starts_with("--- ")
            && !lines[*i].starts_with("diff ")
        {
            let line = lines[*i];
            if line.is_empty() {
                hunk_lines.push(HunkLine::Context(String::new()));
                *i += 1;
                continue;
            }
            match line.chars().next().unwrap_or_default() {
                ' ' => hunk_lines.push(HunkLine::Context(line.chars().skip(1).collect())),
                '+' => hunk_lines.push(HunkLine::Add(line.chars().skip(1).collect())),
                '-' => hunk_lines.push(HunkLine::Delete(line.chars().skip(1).collect())),
                // `\ No newline at end of file` 之类的标记行：忽略
                '\\' => {
                    *i += 1;
                    continue;
                }
                _ => hunk_lines.push(HunkLine::Context(line.to_string())),
            }
            *i += 1;
        }

        hunks.push(Hunk {
            old_start,
            lines: hunk_lines,
        });
    }
    Ok(hunks)
}

/// 解析 hunk 头 `@@ -old_start,old_count +new_start,new_count @@`，只取旧起始行号。
fn parse_hunk_header(header: &str) -> std::result::Result<usize, String> {
    let content = header
        .strip_prefix("@@")
        .and_then(|value| value.rsplit_once("@@"))
        .map(|(inner, _)| inner.trim())
        .ok_or_else(|| format!("invalid hunk header: {header}"))?;
    let old_part = content
        .split_whitespace()
        .next()
        .ok_or_else(|| format!("invalid hunk header (too few parts): {header}"))?;
    let inner = old_part
        .strip_prefix('-')
        .ok_or_else(|| format!("invalid old range in hunk header: '{old_part}'"))?;
    let start = inner
        .split_once(',')
        .map(|(start, _)| start)
        .unwrap_or(inner);
    start
        .parse()
        .map_err(|_| format!("invalid old range start: {start}"))
}

/// 应用单个文件的补丁；任何失败都只影响这个文件。
fn apply_file_patch(cwd: &str, file_patch: &FilePatch) -> FileChange {
    let Some(path_label) = file_patch
        .new_path
        .clone()
        .or_else(|| file_patch.old_path.clone())
    else {
        return FileChange {
            change_type: "error",
            path: "unknown".into(),
            applied: false,
            summary: "error unknown: patch specifies neither old nor new path".into(),
        };
    };
    let is_new_file = file_patch.old_path.is_none();
    let is_delete = file_patch.new_path.is_none();
    let change_type = if is_new_file {
        "created"
    } else if is_delete {
        "deleted"
    } else {
        "updated"
    };

    let resolved = resolve_tool_path(&path_label, cwd);
    if std::fs::symlink_metadata(&resolved)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
    {
        return failed(change_type, &path_label, "refusing to patch a symlink");
    }

    let existing = match std::fs::read_to_string(&resolved) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && is_new_file => None,
        Err(e) => {
            return failed(
                change_type,
                &path_label,
                &format!("failed to read existing file: {e}"),
            );
        }
    };

    let (bom, ending, trailing, mut lines) = match &existing {
        Some(text) => {
            let (bom, body) = edit_diff::strip_bom(text);
            let ending = edit_diff::detect_line_ending(&body);
            let normalized = edit_diff::normalize_to_lf(&body);
            let trailing = normalized.ends_with('\n');
            let lines: Vec<String> = if normalized.is_empty() {
                Vec::new()
            } else {
                normalized
                    .strip_suffix('\n')
                    .unwrap_or(&normalized)
                    .split('\n')
                    .map(str::to_string)
                    .collect()
            };
            (bom, ending, trailing, lines)
        }
        None => (String::new(), "\n", true, Vec::new()),
    };

    if let Err(error) = apply_hunks(&mut lines, &file_patch.hunks) {
        return failed(change_type, &path_label, &error);
    }

    if is_delete {
        if !lines.is_empty() {
            return failed(
                change_type,
                &path_label,
                "delete patch does not remove the full file",
            );
        }
        return match std::fs::remove_file(&resolved) {
            Ok(()) => FileChange {
                change_type: "deleted",
                path: path_label.clone(),
                applied: true,
                summary: format!("deleted {path_label}"),
            },
            Err(e) => failed("deleted", &path_label, &format!("failed to delete: {e}")),
        };
    }

    let mut body = lines.join("\n");
    if trailing && !body.is_empty() {
        body.push('\n');
    }
    let content = format!("{bom}{}", edit_diff::restore_line_endings(&body, ending));

    if is_new_file && let Some(parent) = resolved.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            return failed(
                change_type,
                &path_label,
                &format!("failed to create parent directory: {e}"),
            );
        }
    }
    if let Err(e) = std::fs::write(&resolved, content) {
        return failed(change_type, &path_label, &format!("failed to write: {e}"));
    }

    let (added, removed) = file_patch
        .hunks
        .iter()
        .map(hunk_line_counts)
        .fold((0, 0), |(a, r), (ha, hr)| (a + ha, r + hr));
    FileChange {
        change_type,
        path: path_label.clone(),
        applied: true,
        summary: format!("{change_type} {path_label} (+{added} -{removed})"),
    }
}

/// 构造一个失败结果；`summary` 以 `error <path>:` 开头，便于在汇总里一眼分辨。
fn failed(change_type: &'static str, path: &str, reason: &str) -> FileChange {
    FileChange {
        change_type,
        path: path.to_string(),
        applied: false,
        summary: format!("error {path}: {reason}"),
    }
}

/// 依次应用全部 hunk；用 `line_delta` 跟踪前面 hunk 造成的行偏移。
fn apply_hunks(lines: &mut Vec<String>, hunks: &[Hunk]) -> std::result::Result<(), String> {
    let mut line_delta = 0isize;
    for (index, hunk) in hunks.iter().enumerate() {
        let base = hunk.old_start.saturating_sub(1);
        let anchor = ((base as isize + line_delta).max(0) as usize).min(lines.len());
        let position = find_context_match(lines, hunk, anchor).ok_or_else(|| {
            format!(
                "hunk #{} (line ~{}) failed to apply: context mismatch",
                index + 1,
                hunk.old_start
            )
        })?;
        apply_hunk_in_place(lines, hunk, position).map_err(|e| {
            format!(
                "hunk #{} (line ~{}) failed to apply: {e}",
                index + 1,
                hunk.old_start
            )
        })?;
        let (added, removed) = hunk_line_counts(hunk);
        line_delta += added as isize - removed as isize;
    }
    Ok(())
}

/// 在 `content_start` 处就地套用一个 hunk：逐行校验上下文/删除行，最后 splice 替换。
fn apply_hunk_in_place(
    lines: &mut Vec<String>,
    hunk: &Hunk,
    content_start: usize,
) -> std::result::Result<(), String> {
    let mut source = content_start;
    let mut replacement = Vec::new();

    for hunk_line in &hunk.lines {
        match hunk_line {
            HunkLine::Context(expected) | HunkLine::Delete(expected) => {
                let actual = lines
                    .get(source)
                    .ok_or_else(|| format!("expected line '{expected}' but reached end of file"))?;
                if actual != expected {
                    return Err(format!("expected line '{expected}', got '{actual}'"));
                }
                if matches!(hunk_line, HunkLine::Context(_)) {
                    replacement.push(actual.clone());
                }
                source += 1;
            }
            HunkLine::Add(line) => replacement.push(line.clone()),
        }
    }

    lines.splice(content_start..source, replacement);
    Ok(())
}

/// 找 hunk 的落点：先试锚点，再向前搜，最后向后搜，容忍行偏移。
fn find_context_match(lines: &[String], hunk: &Hunk, anchor: usize) -> Option<usize> {
    let pattern: Vec<&str> = hunk
        .lines
        .iter()
        .filter_map(|line| match line {
            HunkLine::Context(value) | HunkLine::Delete(value) => Some(value.as_str()),
            HunkLine::Add(_) => None,
        })
        .collect();

    if pattern.is_empty() {
        return Some(anchor.min(lines.len()));
    }
    if matches_at(lines, &pattern, anchor) {
        return Some(anchor);
    }

    let window = pattern.len().max(10);
    for offset in (anchor.saturating_sub(window)..anchor).rev() {
        if matches_at(lines, &pattern, offset) {
            return Some(offset);
        }
    }
    let upper = lines.len().saturating_sub(pattern.len());
    ((anchor + 1)..=upper).find(|&offset| matches_at(lines, &pattern, offset))
}

/// 从 `start` 起是否与 `pattern` 逐行相同。
fn matches_at(lines: &[String], pattern: &[&str], start: usize) -> bool {
    if start + pattern.len() > lines.len() {
        return false;
    }
    pattern.iter().enumerate().all(|(index, expected)| {
        lines
            .get(start + index)
            .is_some_and(|line| line == expected)
    })
}

/// 单个 hunk 的 `(新增行数, 删除行数)`。
fn hunk_line_counts(hunk: &Hunk) -> (usize, usize) {
    hunk.lines
        .iter()
        .fold((0, 0), |(added, removed), line| match line {
            HunkLine::Add(_) => (added + 1, removed),
            HunkLine::Delete(_) => (added, removed + 1),
            HunkLine::Context(_) => (added, removed),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 跑一次补丁并返回结果文本。
    async fn run(patch: &str, dir: &std::path::Path) -> ToolResult {
        execute_patch(patch, dir.to_str().unwrap()).await.unwrap()
    }

    /// 三个文件的多文件补丁：更新 + 新建 + 删除，一次全过。
    #[tokio::test]
    async fn applies_multi_file_patch_with_create_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "one\ntwo\nthree\n").unwrap();
        std::fs::write(dir.path().join("gone.txt"), "bye\n").unwrap();

        let patch = "\
--- a/a.txt
+++ b/a.txt
@@ -1,3 +1,3 @@
 one
-two
+TWO
 three
--- /dev/null
+++ b/new.txt
@@ -0,0 +1,2 @@
+hello
+world
--- a/gone.txt
+++ /dev/null
@@ -1 +0,0 @@
-bye
";
        let result = run(patch, dir.path()).await;
        assert!(!result.is_error, "{}", result.text);
        assert!(
            result.text.contains("3 of 3 file(s) changed"),
            "{}",
            result.text
        );

        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "one\nTWO\nthree\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("new.txt")).unwrap(),
            "hello\nworld\n"
        );
        assert!(!dir.path().join("gone.txt").exists());
    }

    /// 一个文件失败不能拖垮其它文件：前一个照常写入，失败的那个原样不动。
    #[tokio::test]
    async fn one_bad_file_does_not_block_the_others() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("ok.txt"), "alpha\n").unwrap();
        std::fs::write(dir.path().join("bad.txt"), "alpha\n").unwrap();

        let patch = "\
--- a/ok.txt
+++ b/ok.txt
@@ -1 +1 @@
-alpha
+ALPHA
--- a/bad.txt
+++ b/bad.txt
@@ -1 +1 @@
-nonexistent
+NOPE
";
        let result = run(patch, dir.path()).await;
        assert!(result.is_error, "有文件失败时结果应标错误");
        assert!(
            result.text.contains("1 of 2 file(s) changed"),
            "{}",
            result.text
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("ok.txt")).unwrap(),
            "ALPHA\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("bad.txt")).unwrap(),
            "alpha\n"
        );
    }

    /// CRLF 与末尾换行必须原样保留。
    #[tokio::test]
    async fn preserves_crlf_and_missing_trailing_newline() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("crlf.txt"), "a\r\nb\r\n").unwrap();
        std::fs::write(dir.path().join("noeol.txt"), "x\ny").unwrap();

        let patch = "\
--- a/crlf.txt
+++ b/crlf.txt
@@ -1,2 +1,2 @@
 a
-b
+B
--- a/noeol.txt
+++ b/noeol.txt
@@ -1,2 +1,2 @@
 x
-y
+Y
";
        let result = run(patch, dir.path()).await;
        assert!(!result.is_error, "{}", result.text);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("crlf.txt")).unwrap(),
            "a\r\nB\r\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("noeol.txt")).unwrap(),
            "x\nY"
        );
    }

    /// 删除补丁若没有删空整个文件，必须拒绝而不是留一个残缺文件。
    #[tokio::test]
    async fn partial_delete_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("keep.txt"), "a\nb\n").unwrap();

        let patch = "\
--- a/keep.txt
+++ /dev/null
@@ -1 +0,0 @@
-a
";
        let result = run(patch, dir.path()).await;
        assert!(result.is_error, "{}", result.text);
        assert!(
            result.text.contains("does not remove the full file"),
            "{}",
            result.text
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("keep.txt")).unwrap(),
            "a\nb\n"
        );
    }

    /// 符号链接一律拒绝，避免补丁跟着链接改到仓外。
    #[cfg(unix)]
    #[tokio::test]
    async fn refuses_to_patch_symlink() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("real.txt"), "a\n").unwrap();
        std::os::unix::fs::symlink("real.txt", dir.path().join("link.txt")).unwrap();

        let patch = "\
--- a/link.txt
+++ b/link.txt
@@ -1 +1 @@
-a
+b
";
        let result = run(patch, dir.path()).await;
        assert!(result.is_error, "{}", result.text);
        assert!(result.text.contains("symlink"), "{}", result.text);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("real.txt")).unwrap(),
            "a\n"
        );
    }

    /// 多个 hunk 的行偏移要按前一个 hunk 的净增行数修正。
    #[tokio::test]
    async fn second_hunk_uses_cumulative_line_delta() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("m.txt"), "1\n2\n3\n4\n5\n6\n7\n8\n").unwrap();

        let patch = "\
--- a/m.txt
+++ b/m.txt
@@ -1,2 +1,3 @@
 1
+1.5
 2
@@ -7,2 +8,2 @@
 7
-8
+EIGHT
";
        let result = run(patch, dir.path()).await;
        assert!(!result.is_error, "{}", result.text);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("m.txt")).unwrap(),
            "1\n1.5\n2\n3\n4\n5\n6\n7\nEIGHT\n"
        );
    }

    /// 补丁文本解析不了时返回 Err（此时没有任何文件被动过）。
    #[tokio::test]
    async fn unparsable_patch_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let err = execute_patch("not a patch", dir.path().to_str().unwrap())
            .await
            .unwrap_err();
        assert!(err.0.contains("patch format error"), "{}", err.0);
    }

    /// `patch_paths` 供 /rollback 提前拍快照：跳过 /dev/null 那侧。
    #[test]
    fn patch_paths_skips_dev_null() {
        let patch = "\
--- a/old.txt
+++ b/old.txt
@@ -1 +1 @@
-a
+b
--- /dev/null
+++ b/new.txt
@@ -0,0 +1 @@
+x
--- a/gone.txt
+++ /dev/null
@@ -1 +0,0 @@
-y
";
        assert_eq!(
            patch_paths(patch),
            vec![
                "old.txt".to_string(),
                "new.txt".to_string(),
                "gone.txt".to_string()
            ]
        );
    }
}
