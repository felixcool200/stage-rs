pub struct ConflictState {
    pub file_path: String,
    pub sections: Vec<ConflictSection>,
    pub current_section: usize,
    /// Lines before first conflict
    pub prefix: Vec<String>,
    /// Branch name from <<<<<<< marker (e.g. "HEAD" or "master")
    pub left_name: String,
    /// Branch name from >>>>>>> marker (e.g. "feature-branch")
    pub right_name: String,
}

#[derive(Clone)]
pub struct ConflictSection {
    pub ours: Vec<String>,
    pub theirs: Vec<String>,
    /// Lines between this conflict and the next
    pub suffix: Vec<String>,
}

pub(crate) struct ParsedConflicts {
    pub prefix: Vec<String>,
    pub sections: Vec<ConflictSection>,
    pub left_name: String,
    pub right_name: String,
}

/// Whether `line` is a conflict marker: exactly seven of `ch`, then whitespace
/// or the end of the line. Longer runs are content, such as a heading underline.
fn is_marker(line: &str, ch: char) -> bool {
    let rest = line.trim_start_matches(ch);
    line.len() - rest.len() == 7 && (rest.is_empty() || rest.starts_with(char::is_whitespace))
}

pub fn parse_conflicts(content: &str) -> Option<ParsedConflicts> {
    let lines: Vec<&str> = content.lines().collect();
    let mut sections = Vec::new();
    let mut prefix = Vec::new();
    let mut i = 0;
    let mut in_prefix = true;
    let mut left_name = String::new();
    let mut right_name = String::new();

    while i < lines.len() {
        if is_marker(lines[i], '<') {
            in_prefix = false;
            // Extract left branch name from "<<<<<<< NAME"
            if left_name.is_empty() {
                left_name = lines[i].trim_start_matches('<').trim().to_string();
            }
            let mut ours = Vec::new();
            i += 1;
            while i < lines.len() && !is_marker(lines[i], '|') && !is_marker(lines[i], '=') {
                ours.push(lines[i].to_string());
                i += 1;
            }
            // merge.conflictStyle=diff3 puts the common ancestor after "|||||||"
            while i < lines.len() && !is_marker(lines[i], '=') {
                i += 1;
            }
            i += 1; // skip =======
            let mut theirs = Vec::new();
            while i < lines.len() && !is_marker(lines[i], '>') {
                theirs.push(lines[i].to_string());
                i += 1;
            }
            // Extract right branch name from ">>>>>>> NAME"
            if i < lines.len() && right_name.is_empty() {
                right_name = lines[i].trim_start_matches('>').trim().to_string();
            }
            i += 1; // skip >>>>>>>
                    // Collect suffix lines until next conflict or end
            let mut suffix = Vec::new();
            while i < lines.len() && !is_marker(lines[i], '<') {
                suffix.push(lines[i].to_string());
                i += 1;
            }
            sections.push(ConflictSection {
                ours,
                theirs,
                suffix,
            });
        } else {
            if in_prefix {
                prefix.push(lines[i].to_string());
            }
            i += 1;
        }
    }

    if sections.is_empty() {
        None
    } else {
        if left_name.is_empty() {
            left_name = "left".to_string();
        }
        if right_name.is_empty() {
            right_name = "right".to_string();
        }
        Some(ParsedConflicts {
            prefix,
            sections,
            left_name,
            right_name,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_empty_input_returns_none() {
        assert!(parse_conflicts("").is_none());
    }

    #[test]
    fn test_parse_no_markers_returns_none() {
        assert!(parse_conflicts("just a normal file\nno markers here\n").is_none());
    }

    #[test]
    fn test_parse_single_conflict_extracts_branch_names() {
        let content =
            "before\n<<<<<<< HEAD\nours line\n=======\ntheirs line\n>>>>>>> feature-x\nafter\n";
        let parsed = parse_conflicts(content).expect("should parse");
        assert_eq!(parsed.prefix, vec!["before".to_string()]);
        assert_eq!(parsed.sections.len(), 1);
        assert_eq!(parsed.sections[0].ours, vec!["ours line".to_string()]);
        assert_eq!(parsed.sections[0].theirs, vec!["theirs line".to_string()]);
        assert_eq!(parsed.sections[0].suffix, vec!["after".to_string()]);
        assert_eq!(parsed.left_name, "HEAD");
        assert_eq!(parsed.right_name, "feature-x");
    }

    #[test]
    fn test_parse_bare_markers_fall_back_to_default_names() {
        let content = "<<<<<<<\nA\n=======\nB\n>>>>>>>\n";
        let parsed = parse_conflicts(content).expect("should parse");
        assert_eq!(parsed.left_name, "left");
        assert_eq!(parsed.right_name, "right");
    }

    #[test]
    fn test_parse_multiple_conflicts_attach_suffix_to_section() {
        let content = "head\n<<<<<<< a\nx\n=======\ny\n>>>>>>> b\nmiddle\n<<<<<<< a\np\n=======\nq\n>>>>>>> b\ntail\n";
        let parsed = parse_conflicts(content).expect("should parse");
        assert_eq!(parsed.prefix, vec!["head".to_string()]);
        assert_eq!(parsed.sections.len(), 2);
        assert_eq!(parsed.sections[0].suffix, vec!["middle".to_string()]);
        assert_eq!(parsed.sections[1].suffix, vec!["tail".to_string()]);
    }

    #[test]
    fn test_parse_branch_names_captured_from_first_section_only() {
        let content = "<<<<<<< first-left\na\n=======\nb\n>>>>>>> first-right\n<<<<<<< other-left\nc\n=======\nd\n>>>>>>> other-right\n";
        let parsed = parse_conflicts(content).expect("should parse");
        assert_eq!(parsed.left_name, "first-left");
        assert_eq!(parsed.right_name, "first-right");
    }

    #[test]
    fn test_parse_missing_closing_marker_still_returns_section() {
        // Pins current behavior: a section without a trailing >>>>>>> still
        // yields Some(...). "theirs" absorbs every line from ======= to EOF
        // and right_name falls back since no closing marker is found.
        let content = "<<<<<<< HEAD\nours\n=======\ntheirs\nmore theirs\n";
        let parsed = parse_conflicts(content).expect("should parse");
        assert_eq!(parsed.sections.len(), 1);
        assert_eq!(parsed.sections[0].ours, vec!["ours".to_string()]);
        assert_eq!(
            parsed.sections[0].theirs,
            vec!["theirs".to_string(), "more theirs".to_string()]
        );
        assert_eq!(parsed.right_name, "right");
    }

    #[test]
    fn test_parse_diff3_leaves_base_out_of_ours() {
        // A recursive merge can nest longer markers inside the base
        let content = "<<<<<<< HEAD\nours\n||||||| 1234567\n<<<<<<<<< a\nbase\n=========\nbase\n>>>>>>>>> b\n=======\ntheirs\n>>>>>>> feature\ntail\n";
        let parsed = parse_conflicts(content).expect("should parse");
        assert_eq!(parsed.sections.len(), 1);
        assert_eq!(parsed.sections[0].ours, ["ours"]);
        assert_eq!(parsed.sections[0].theirs, ["theirs"]);
        assert_eq!(parsed.sections[0].suffix, ["tail"]);
    }

    #[test]
    fn test_parse_heading_underline_is_not_a_marker() {
        let content = "<<<<<<< HEAD\nTitle\n==========\n=======\nOther\n>>>>>>> feature\n";
        let parsed = parse_conflicts(content).expect("should parse");
        assert_eq!(parsed.sections[0].ours, ["Title", "=========="]);
        assert_eq!(parsed.sections[0].theirs, ["Other"]);
    }
}
