//! Reads the Markdown that language servers describe a name with.

pub struct TextLine {
    pub text: String,
    /// The language that code is marked with, or empty. None if it isn't code
    pub language: Option<String>,
}

/// The lines to show: code as it is, and the rest as plain text.
// shortcut: bold, tables, and HTML stay as written, use a Markdown parser if
// that turns out hard to read
pub fn read(markdown: &str) -> Vec<TextLine> {
    let mut lines = Vec::new();
    let mut prose = String::new();
    // The marks around the code that is being read, and its language
    let mut code: Option<(&str, &str)> = None;
    for line in markdown.trim().lines() {
        let after_marks = line.trim().trim_start_matches('`');
        let marks = &line.trim()[..line.trim().len() - after_marks.len()];
        match code {
            Some((start, _)) if marks.len() >= start.len() && after_marks.is_empty() => {
                code = None;
            }
            Some((_, language)) => lines.push(TextLine {
                text: line.trim_end().replace('\t', "    "),
                language: Some(language.into()),
            }),
            None if marks.len() >= 3 && !after_marks.contains('`') => {
                add_prose(&mut prose, &mut lines);
                let language = after_marks.trim().split([',', ' ']).next();
                code = Some((marks, language.unwrap_or_default()));
            }
            None => {
                let heading = line.trim_start_matches('#');
                prose += match line.trim_end() {
                    // A line across the page
                    "---" => "",
                    _ if heading.len() < line.len() && heading.starts_with(' ') => heading.trim(),
                    line => line,
                };
                prose.push('\n');
            }
        }
    }
    add_prose(&mut prose, &mut lines);
    // Servers put several empty lines between the parts
    lines.dedup_by(|a, b| a.text.is_empty() && b.text.is_empty());
    lines
}

fn add_prose(prose: &mut String, lines: &mut Vec<TextLine>) {
    let text = plain_text(&std::mem::take(prose));
    lines.extend(text.lines().map(|line| TextLine {
        text: line.trim_end().replace('\t', "    "),
        language: None,
    }));
}

/// Links and code without their marks, and escaped characters as they are read.
fn plain_text(markdown: &str) -> String {
    const ENTITIES: [(&str, char); 5] = [
        ("&nbsp;", ' '),
        ("&lt;", '<'),
        ("&gt;", '>'),
        ("&quot;", '"'),
        ("&amp;", '&'),
    ];
    let mut text = String::new();
    // Where each "[" is in the text
    let mut brackets = Vec::new();
    let mut rest = markdown;
    while let Some(c) = rest.chars().next() {
        let after = &rest[c.len_utf8()..];
        rest = match c {
            '\\' if after.starts_with(|c: char| c.is_ascii_punctuation()) => {
                text.push_str(&after[..1]);
                &after[1..]
            }
            '&' => {
                let entity = ENTITIES.iter().find(|(name, _)| rest.starts_with(name));
                let (name, c) = entity.unwrap_or(&("&", '&'));
                text.push(*c);
                &rest[name.len()..]
            }
            '`' => {
                let after = rest.trim_start_matches('`');
                let marks = &rest[..rest.len() - after.len()];
                match after.split_once(marks) {
                    Some((code, after)) if !code.contains("\n\n") => {
                        text.push_str(code);
                        after
                    }
                    _ => {
                        text.push_str(marks);
                        after
                    }
                }
            }
            '[' => {
                brackets.push(text.len());
                text.push(c);
                after
            }
            ']' => match (brackets.pop(), address_len(after)) {
                (Some(start), Some(len)) => {
                    text.remove(start);
                    &after[len..]
                }
                _ => {
                    text.push(c);
                    after
                }
            },
            _ => {
                text.push(c);
                after
            }
        };
    }
    text
}

/// The length of the "(address)" after the words of a link, if there is one.
fn address_len(text: &str) -> Option<usize> {
    let mut depth = 0;
    for (i, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        if depth <= 0 {
            return (i > 0).then_some(i + 1);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each line, with the language before code.
    fn shown(markdown: &str) -> Vec<String> {
        let show = |line: TextLine| match line.language {
            Some(language) => format!("{language}|{}", line.text),
            None => line.text,
        };
        read(markdown).into_iter().map(show).collect()
    }

    #[test]
    fn test_what_the_servers_send() {
        let rust_analyzer = "\n```rust\nr\n```\n\n```rust\npub fn add(a: u32) -> u32\n```\n\n---\n\n\
            Adds. See [`Option`](https://a.b/enum.html), [the\nbook](https://a.b/x_(y)) and [`Vec`].\n\n\
            # Panics\n\n* never\\_ever\n\n```text\na \\--> b\n```";
        assert_eq!(
            shown(rust_analyzer),
            [
                "rust|r",
                "",
                "rust|pub fn add(a: u32) -> u32",
                "",
                "Adds. See Option, the",
                "book and [Vec].",
                "",
                "Panics",
                "",
                "* never_ever",
                "",
                "text|a \\--> b",
            ]
        );
        let pyright = "```python\n(function) def add(\n    a: int\n) -> int\n```\n---\n\
            Adds \\*things\\*.\n\nArgs:  \n&nbsp;&nbsp;a: the &lt;int&gt;\n\n```\n>>> add(1)\n```";
        assert_eq!(
            shown(pyright),
            [
                "python|(function) def add(",
                "python|    a: int",
                "python|) -> int",
                "",
                "Adds *things*.",
                "",
                "Args:",
                "  a: the <int>",
                "",
                "|>>> add(1)",
            ]
        );
        let clangd = "### instance\\-method `push_back`  \n\n---\n→ `void`  \nParameters\\:  \n\
            - `T<int> && __x`\n\nx \\* 2 \\[1\\]\\(a\\)\n\n---\n```cpp\nvoid push_back(T<int> &&__x)\n```";
        assert_eq!(
            shown(clangd),
            [
                "instance-method push_back",
                "",
                "→ void",
                "Parameters:",
                "- T<int> && __x",
                "",
                "x * 2 [1](a)",
                "",
                "cpp|void push_back(T<int> &&__x)",
            ]
        );
    }

    #[test]
    fn test_marks_that_do_not_match() {
        for text in [
            "a ` b", "a[0] & b", "x](y) [", "[a](b", "\\", "\\ö", "#[test]", "`a", "&lt",
        ] {
            assert_eq!(shown(text), [text]);
        }
        assert_eq!(shown("one `\n\ntwo `"), ["one `", "", "two `"]);
        assert_eq!(shown("`` a`b ``"), [" a`b"]);
        // Code without an end, and code in code
        assert_eq!(shown("````md,x\n```\n\ty"), ["md|```", "md|    y"]);
        assert!(shown("").is_empty());
    }
}
