use color_eyre::{eyre::eyre, Result};
use git2::Repository;
use similar::{ChangeTag, TextDiff};
use std::path::Path;

#[derive(Debug, Clone)]
pub struct DiffLine {
    pub content: String,
    pub kind: DiffLineKind,
    pub hunk_index: Option<usize>,
    /// 1-based line number in this side's file (None for spacers and headers)
    pub line_no: Option<usize>,
    /// The original text, kept when `content` had its tabs expanded for display
    raw: Option<String>,
}

impl DiffLine {
    /// A line that isn't part of either file, such as a header or a spacer.
    pub fn label(content: String, kind: DiffLineKind, hunk_index: Option<usize>) -> Self {
        Self {
            content,
            kind,
            hunk_index,
            line_no: None,
            raw: None,
        }
    }

    fn numbered(
        text: &str,
        kind: DiffLineKind,
        hunk_index: Option<usize>,
        index: Option<usize>,
    ) -> Self {
        Self {
            content: text.replace('\t', "    "),
            kind,
            hunk_index,
            line_no: index.map(|i| i + 1),
            raw: text.contains('\t').then(|| text.to_string()),
        }
    }

    /// The text as it is in the file.
    pub fn source(&self) -> &str {
        self.raw.as_deref().unwrap_or(&self.content)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffLineKind {
    Equal,
    Added,
    Removed,
    Spacer,
}

#[derive(Debug, Clone)]
pub struct Hunk {
    pub display_start: usize,
    pub display_end: usize, // exclusive
}

/// Get diff content for a file.
/// For unstaged/untracked files: index (or HEAD) vs working tree.
/// For staged files: HEAD vs index.
pub fn get_diff_content(repo: &Repository, path: &str, staged: bool) -> Result<(String, String)> {
    if staged {
        let head_content = get_head_content(repo, path).unwrap_or_default();
        let index_content = get_index_content(repo, path).unwrap_or_default();
        Ok((head_content, index_content))
    } else {
        let workdir = repo.workdir().ok_or_else(|| eyre!("bare repo"))?;
        let full_path = workdir.join(path);

        let workdir_content = if full_path.is_symlink() {
            // Git stores a symlink as its target path
            std::fs::read_link(&full_path)?
                .to_string_lossy()
                .into_owned()
        } else if full_path.exists() {
            std::fs::read_to_string(&full_path)?
        } else {
            String::new()
        };

        let index_content = get_index_content(repo, path)
            .or_else(|_| get_head_content(repo, path))
            .unwrap_or_default();

        Ok((index_content, workdir_content))
    }
}

fn get_index_content(repo: &Repository, path: &str) -> Result<String> {
    let index = repo.index()?;
    let entry = index
        .get_path(Path::new(path), 0)
        .ok_or_else(|| eyre!("file not in index"))?;
    let blob = repo.find_blob(entry.id)?;
    Ok(String::from_utf8_lossy(blob.content()).to_string())
}

fn get_head_content(repo: &Repository, path: &str) -> Result<String> {
    let head = repo.head()?;
    let tree = head.peel_to_tree()?;
    let entry = tree
        .get_path(Path::new(path))
        .map_err(|e| eyre!("not in HEAD: {e}"))?;
    let blob = repo
        .find_blob(entry.id())
        .map_err(|e| eyre!("not a blob: {e}"))?;
    Ok(String::from_utf8_lossy(blob.content()).to_string())
}

/// Compute side-by-side diff lines and hunks.
pub fn compute_diff(old: &str, new: &str) -> (Vec<DiffLine>, Vec<DiffLine>, Vec<Hunk>) {
    let diff = TextDiff::from_lines(old, new);
    let mut left_lines = Vec::new();
    let mut right_lines = Vec::new();
    let mut hunks = Vec::new();

    let mut current_hunk_start: Option<usize> = None;
    let mut hunk_index: usize = 0;

    for change in diff.iter_all_changes() {
        let text = change.value().trim_end_matches('\n');
        let display_row = left_lines.len();

        match change.tag() {
            ChangeTag::Equal => {
                if let Some(start) = current_hunk_start.take() {
                    hunks.push(Hunk {
                        display_start: start,
                        display_end: display_row,
                    });
                    hunk_index += 1;
                }

                let equal = DiffLineKind::Equal;
                left_lines.push(DiffLine::numbered(
                    text,
                    equal.clone(),
                    None,
                    change.old_index(),
                ));
                right_lines.push(DiffLine::numbered(text, equal, None, change.new_index()));
            }
            ChangeTag::Delete => {
                if current_hunk_start.is_none() {
                    current_hunk_start = Some(display_row);
                }

                let hunk = Some(hunk_index);
                left_lines.push(DiffLine::numbered(
                    text,
                    DiffLineKind::Removed,
                    hunk,
                    change.old_index(),
                ));
                right_lines.push(DiffLine::label(String::new(), DiffLineKind::Spacer, hunk));
            }
            ChangeTag::Insert => {
                if current_hunk_start.is_none() {
                    current_hunk_start = Some(display_row);
                }

                let hunk = Some(hunk_index);
                left_lines.push(DiffLine::label(String::new(), DiffLineKind::Spacer, hunk));
                right_lines.push(DiffLine::numbered(
                    text,
                    DiffLineKind::Added,
                    hunk,
                    change.new_index(),
                ));
            }
        }
    }

    if let Some(start) = current_hunk_start {
        hunks.push(Hunk {
            display_start: start,
            display_end: left_lines.len(),
        });
    }

    (left_lines, right_lines, hunks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compute_diff_hunk_count() {
        let old = "a\nb\nc\nd\ne\n";
        let new = "a\nB\nc\nd\nE\n";

        let (_, _, hunks) = compute_diff(old, new);
        assert_eq!(hunks.len(), 2);
    }

    #[test]
    fn test_compute_diff_numbers_file_lines_not_rows() {
        let (left, right, _) = compute_diff("a\nold\nb\n", "a\nnew 1\nnew 2\nb\n");
        let numbers = |lines: &[DiffLine]| lines.iter().map(|l| l.line_no).collect::<Vec<_>>();
        assert_eq!(numbers(&left), [Some(1), Some(2), None, None, Some(3)]);
        assert_eq!(numbers(&right), [Some(1), None, Some(2), Some(3), Some(4)]);
    }

    #[test]
    fn test_compute_diff_expands_tabs_but_keeps_source() {
        let (_, right, _) = compute_diff("", "\tindented\n");
        assert_eq!(right[0].content, "    indented");
        assert_eq!(right[0].source(), "\tindented");
    }

    #[test]
    fn test_compute_diff_empty_strings() {
        let (left, right, hunks) = compute_diff("", "");
        assert!(left.is_empty());
        assert!(right.is_empty());
        assert!(hunks.is_empty());
    }

    #[test]
    fn test_compute_diff_identical_input() {
        let text = "line1\nline2\nline3\n";
        let (left, right, hunks) = compute_diff(text, text);
        assert!(hunks.is_empty());
        assert!(left.iter().all(|l| l.kind == DiffLineKind::Equal));
        assert!(right.iter().all(|l| l.kind == DiffLineKind::Equal));
    }

    #[test]
    fn test_compute_diff_all_added() {
        let (left, right, hunks) = compute_diff("", "a\nb\n");
        assert_eq!(hunks.len(), 1);
        assert!(left.iter().all(|l| l.kind == DiffLineKind::Spacer));
        assert!(right.iter().all(|l| l.kind == DiffLineKind::Added));
    }

    #[test]
    fn test_compute_diff_all_removed() {
        let (left, right, hunks) = compute_diff("a\nb\n", "");
        assert_eq!(hunks.len(), 1);
        assert!(left.iter().all(|l| l.kind == DiffLineKind::Removed));
        assert!(right.iter().all(|l| l.kind == DiffLineKind::Spacer));
    }

    #[test]
    fn test_compute_diff_left_right_same_length() {
        let old = "a\nb\nc\n";
        let new = "a\nX\nc\n";
        let (left, right, _) = compute_diff(old, new);
        assert_eq!(left.len(), right.len());
    }

    #[test]
    fn test_compute_diff_hunk_indices_consistent() {
        let old = "a\nb\nc\nd\ne\n";
        let new = "a\nB\nc\nd\nE\n";
        let (left, right, hunks) = compute_diff(old, new);

        // All changed lines should have hunk_index set
        for line in &left {
            if line.kind != DiffLineKind::Equal {
                assert!(line.hunk_index.is_some());
            }
        }
        for line in &right {
            if line.kind != DiffLineKind::Equal {
                assert!(line.hunk_index.is_some());
            }
        }

        // Hunk ranges should be valid
        for hunk in &hunks {
            assert!(hunk.display_start < hunk.display_end);
            assert!(hunk.display_end <= left.len());
        }
    }
}
