//! Search for text in the files of the project.

use crate::git;
use crate::lsp::Location;
use std::path::PathBuf;

// shortcut: larger files are skipped, read them in pieces if that hides something
const MAX_SIZE: u64 = 20 << 20;

/// More is too much to go through: the text is too common.
pub const MAX_FOUND: usize = 1000;

/// The lines with `query` in them, from the first files first. As when looking
/// for a file, capitals only matter if you type them. Stops when `is_old`, since
/// each key that is typed starts a new search.
pub fn find(files: &[PathBuf], query: &str, is_old: &(dyn Fn() -> bool + Sync)) -> Vec<Location> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let share = files.len().div_ceil(threads).max(1);
    let mut found = std::thread::scope(|scope| {
        let shares = files.chunks(share);
        let threads: Vec<_> = shares
            .map(|files| scope.spawn(move || find_in(files, query, is_old)))
            .collect();
        let found = threads.into_iter().filter_map(|t| t.join().ok());
        found.flatten().collect::<Vec<_>>()
    });
    found.truncate(MAX_FOUND);
    found
}

fn find_in(files: &[PathBuf], query: &str, is_old: &dyn Fn() -> bool) -> Vec<Location> {
    let any_case = !query.contains(char::is_uppercase);
    let matches = |text: &str| match any_case {
        true => text.to_lowercase().contains(query),
        false => text.contains(query),
    };
    let mut found = Vec::new();
    for file in files {
        if found.len() >= MAX_FOUND || is_old() {
            break;
        }
        let is_readable = |m: std::fs::Metadata| m.is_file() && m.len() <= MAX_SIZE;
        // Not links: what is shown of those is the path they lead to
        if !std::fs::symlink_metadata(file).is_ok_and(is_readable) {
            continue;
        }
        // Binary files have nothing to show
        let text = git::read_text(file).unwrap_or_default();
        if !matches(&text) {
            continue;
        }
        let lines = text.lines().enumerate().filter(|(_, line)| matches(line));
        found.extend(lines.map(|(i, _)| Location {
            file: file.clone(),
            line: i + 1,
            scope: String::new(),
        }));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_find() {
        let dir = tempfile::TempDir::new().unwrap();
        let file = |name: &str, content: &[u8]| {
            let file = dir.path().join(name);
            std::fs::write(&file, content).unwrap();
            file
        };
        let mut files = vec![
            file("a.rs", b"let Max = f(x);\nMAX\n\nmaximum\n"),
            file("b.txt", "Größe [max]".as_bytes()),
            file("c.png", b"max\0"),
            dir.path().join("deleted"),
        ];
        let lines = |files: &[PathBuf], query| -> Vec<String> {
            let place = |at: Location| {
                let name = at.file.file_name().unwrap().to_string_lossy();
                format!("{name}:{}", at.line)
            };
            find(files, query, &|| false)
                .into_iter()
                .map(place)
                .collect()
        };
        assert_eq!(
            lines(&files, "max"),
            ["a.rs:1", "a.rs:2", "a.rs:4", "b.txt:1"]
        );
        assert_eq!(lines(&files, "Max"), ["a.rs:1"]);
        assert_eq!(lines(&files, "größe [m"), ["b.txt:1"]);
        assert_eq!(lines(&files, "f(x)"), ["a.rs:1"], "not a pattern");
        assert!(lines(&files, "nothing").is_empty());
        assert!(lines(&files, " ").is_empty());
        assert!(lines(&[], "max").is_empty());
        assert!(find(&files, "max", &|| true).is_empty(), "stopped");

        let link = dir.path().join("link");
        std::os::unix::fs::symlink("a.rs", &link).unwrap();
        assert!(lines(&[link], "max").is_empty());

        files.push(file("many", "max\n".repeat(MAX_FOUND).as_bytes()));
        let found = lines(&files, "max");
        assert_eq!((found.len(), found[0].as_str()), (MAX_FOUND, "a.rs:1"));
    }
}
