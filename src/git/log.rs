use super::diff::compute_diff;
use color_eyre::{eyre::OptionExt, Result};
use git2::{BlameOptions, Commit, Oid, Repository};
use std::path::Path;

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub oid: Oid,
    pub hash: String,
    pub author: String,
    pub date: String,
    pub message: String,
    pub refs: Vec<String>,
}

pub fn get_log(repo: &Repository, max_count: usize) -> Result<Vec<LogEntry>> {
    // Build a map of commit OID -> ref names (branches and tags)
    let mut ref_map: std::collections::HashMap<git2::Oid, Vec<String>> =
        std::collections::HashMap::new();
    if let Ok(refs) = repo.references() {
        for reference in refs.flatten() {
            let name = if let Some(shorthand) = reference.shorthand() {
                shorthand.to_string()
            } else {
                continue;
            };
            // Resolve to the commit OID (handles annotated tags too)
            if let Ok(target) = reference.peel_to_commit() {
                ref_map.entry(target.id()).or_default().push(name);
            }
        }
    }

    let mut revwalk = repo.revwalk()?;
    revwalk.push_head()?;
    revwalk.set_sorting(git2::Sort::TIME)?;

    let mut entries = Vec::new();
    for oid in revwalk.take(max_count).flatten() {
        let refs = ref_map.remove(&oid).unwrap_or_default();
        entries.push(log_entry(&repo.find_commit(oid)?, refs));
    }

    Ok(entries)
}

fn log_entry(commit: &Commit, refs: Vec<String>) -> LogEntry {
    LogEntry {
        oid: commit.id(),
        hash: commit.id().to_string()[..7].to_string(),
        author: commit.author().name().unwrap_or("unknown").to_string(),
        // As `git log` does, in the time zone it was made in
        date: format_timestamp(
            commit.time().seconds() + i64::from(commit.time().offset_minutes()) * 60,
        ),
        message: commit.summary().unwrap_or("").to_string(),
        refs,
    }
}

/// Look up a commit by its full hash.
pub fn find_commit(repo: &Repository, hash: &str) -> Result<LogEntry> {
    Ok(log_entry(
        &repo.find_commit(Oid::from_str(hash)?)?,
        Vec::new(),
    ))
}

#[derive(Debug, Clone)]
pub struct BlameLine {
    pub hash: String,
    pub author: String,
}

/// Who last changed each line of `path`, as it was in the commit `at`. With a
/// `staged` version, the lines of that one.
pub fn get_blame(
    repo: &Repository,
    path: &str,
    at: Option<Oid>,
    staged: Option<Oid>,
) -> Result<Vec<BlameLine>> {
    let at = at.ok_or_eyre("there is no earlier commit")?;
    let mut opts = BlameOptions::new();
    opts.newest_commit(at);
    let spec = repo.blame_file(Path::new(path), Some(&mut opts))?;
    let mut lines = Vec::new();
    for i in 0..spec.len() {
        let hunk = spec.get_index(i).unwrap();
        let oid = hunk.final_commit_id();
        let hash = oid.to_string()[..7].to_string();
        let author = repo
            .find_commit(oid)
            .ok()
            .and_then(|c| c.author().name().map(String::from))
            .unwrap_or_default();
        let count = hunk.lines_in_hunk();
        for _ in 0..count {
            lines.push(BlameLine {
                hash: hash.clone(),
                author: author.clone(),
            });
        }
    }
    let committed = repo
        .find_commit(at)?
        .tree()?
        .get_path(Path::new(path))?
        .id();
    let Some(staged) = staged.filter(|&staged| staged != committed) else {
        return Ok(lines);
    };
    // Not with git2's blame_buffer, which mixes up the lines
    let text = |id| -> Result<String> {
        Ok(String::from_utf8_lossy(repo.find_blob(id)?.content()).into_owned())
    };
    let (old, new, _) = compute_diff(&text(committed)?, &text(staged)?);
    let rows = old
        .iter()
        .zip(&new)
        .filter(|(_, new)| new.line_no.is_some());
    let blame = rows.map(
        |(old, _)| match old.line_no.and_then(|n| lines.get(n - 1)) {
            Some(line) => line.clone(),
            None => BlameLine {
                hash: "staged".into(),
                author: String::new(),
            },
        },
    );
    Ok(blame.collect())
}

pub(crate) fn format_timestamp(secs: i64) -> String {
    // Simple timestamp formatting without chrono dependency
    // Unix epoch: 1970-01-01
    let days = secs / 86400;
    let time_of_day = secs % 86400;
    let hours = time_of_day / 3600;
    let minutes = (time_of_day % 3600) / 60;

    // Calculate year/month/day from days since epoch
    let mut y = 1970;
    let mut remaining = days;

    loop {
        let days_in_year = if is_leap(y) { 366 } else { 365 };
        if remaining < days_in_year {
            break;
        }
        remaining -= days_in_year;
        y += 1;
    }

    let month_days = if is_leap(y) {
        [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
    } else {
        [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
    };

    let mut m = 0;
    for days_in_month in month_days {
        if remaining < days_in_month {
            break;
        }
        remaining -= days_in_month;
        m += 1;
    }

    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        y,
        m + 1,
        remaining + 1,
        hours,
        minutes
    )
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_helpers::TestRepo;

    // ── Pure function tests (no repo) ──

    #[test]
    fn test_is_leap_common_years() {
        assert!(!is_leap(1900));
        assert!(!is_leap(2001));
        assert!(!is_leap(2100));
    }

    #[test]
    fn test_is_leap_leap_years() {
        assert!(is_leap(2000));
        assert!(is_leap(2004));
        assert!(is_leap(2024));
    }

    #[test]
    fn test_format_timestamp_epoch() {
        assert_eq!(format_timestamp(0), "1970-01-01 00:00");
    }

    #[test]
    fn test_format_timestamp_known_date() {
        // 2024-01-01 00:00 UTC
        assert_eq!(format_timestamp(1704067200), "2024-01-01 00:00");
    }

    #[test]
    fn test_format_timestamp_end_of_year() {
        // 2024-12-31 23:59 UTC
        assert_eq!(format_timestamp(1735689540), "2024-12-31 23:59");
    }

    #[test]
    fn test_format_timestamp_leap_day() {
        // 2024-02-29 12:00 UTC
        assert_eq!(format_timestamp(1709208000), "2024-02-29 12:00");
    }

    #[test]
    fn test_format_timestamp_march_1_non_leap() {
        // 2023-03-01 00:00 UTC
        assert_eq!(format_timestamp(1677628800), "2023-03-01 00:00");
    }

    #[test]
    fn test_format_timestamp_negative() {
        // Pre-1970: documents behavior (may produce unusual output)
        let result = format_timestamp(-86400);
        // Just ensure it doesn't panic; the exact output for negative is undefined
        assert!(!result.is_empty());
    }

    // ── Repo-based tests ──

    #[test]
    fn test_get_log_returns_entries() {
        let tr = TestRepo::with_initial_commit();
        tr.add_and_commit("hello.txt", "v2\n", "Second commit");
        tr.add_and_commit("hello.txt", "v3\n", "Third commit");
        let entries = get_log(&tr.repo, 100).unwrap();
        assert_eq!(entries.len(), 3);
        // All messages should be present
        let messages: Vec<&str> = entries.iter().map(|e| e.message.as_str()).collect();
        assert!(messages.contains(&"Initial commit"));
        assert!(messages.contains(&"Second commit"));
        assert!(messages.contains(&"Third commit"));
    }

    #[test]
    fn test_get_log_max_count() {
        let tr = TestRepo::with_initial_commit();
        tr.add_and_commit("hello.txt", "v2\n", "Second");
        tr.add_and_commit("hello.txt", "v3\n", "Third");
        let entries = get_log(&tr.repo, 2).unwrap();
        assert_eq!(entries.len(), 2);
    }

    #[test]
    fn test_get_log_includes_refs() {
        let tr = TestRepo::with_initial_commit();
        let entries = get_log(&tr.repo, 10).unwrap();
        // The HEAD commit should have the branch name in refs
        let head_entry = &entries[0];
        let has_branch_ref = head_entry.refs.iter().any(|r| r == "main" || r == "master");
        assert!(has_branch_ref, "refs: {:?}", head_entry.refs);
    }

    #[test]
    fn test_get_blame() {
        let tr = TestRepo::with_initial_commit();
        let lines = get_blame(
            &tr.repo,
            "hello.txt",
            tr.repo.head().unwrap().target(),
            None,
        )
        .unwrap();
        assert_eq!(lines.len(), 1); // "hello\n" is one line
        assert_eq!(lines[0].hash.len(), 7);
        assert_eq!(lines[0].author, "Test User");
    }

    #[test]
    fn test_blame_of_staged_lines() {
        let tr = TestRepo::new();
        // Each line says which commit wrote it
        tr.add_and_commit("a.txt", "1 a\n1 b\n1 c\n1 d\n", "1");
        tr.add_and_commit("a.txt", "1 a\n1 b\n2 e\n1 c\n1 d\n", "2");
        let head = tr.repo.head().unwrap().peel_to_commit().unwrap();
        let first = head.parent_id(0).unwrap().to_string();
        for staged in [
            "1 a\n1 b\n2 e\n1 c\n1 d\n",
            "staged\nstaged\n1 a\n1 b\n2 e\n1 c\n1 d\n",
            "1 b\nstaged\n2 e\n1 d\nstaged\n",
            "1 a\n2 e\nstaged\nstaged\n1 c\n",
            "staged\n",
            "",
        ] {
            let blob = tr.repo.blob(staged.as_bytes()).unwrap();
            let blame = get_blame(&tr.repo, "a.txt", Some(head.id()), Some(blob)).unwrap();
            assert_eq!(blame.len(), staged.lines().count());
            for (line, blame) in staged.lines().zip(blame) {
                let hash = match &line[..2] {
                    "1 " => first[..7].to_string(),
                    "2 " => head.id().to_string()[..7].to_string(),
                    _ => "staged".to_string(),
                };
                assert_eq!(blame.hash, hash, "{line} in {staged:?}");
            }
        }
    }

    #[test]
    fn test_log_shows_the_time_where_the_commit_was_made() {
        let tr = TestRepo::with_initial_commit();
        let head = tr.repo.head().unwrap().peel_to_commit().unwrap();
        let time = git2::Time::new(1_704_067_200 - 1800, 60);
        let sig = git2::Signature::new("A", "a@example.com", &time).unwrap();
        let tree = head.tree().unwrap();
        tr.repo
            .commit(Some("HEAD"), &sig, &sig, "late", &tree, &[&head])
            .unwrap();
        let log = get_log(&tr.repo, 10).unwrap();
        let late = log.iter().find(|e| e.message == "late").unwrap();
        assert_eq!(late.date, "2024-01-01 00:30");
    }
}
