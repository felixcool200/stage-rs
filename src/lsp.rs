//! Go to definition, answered by the language's own server. This is the small
//! part of the Language Server Protocol that takes; stage-rs never edits, so
//! it needs nothing else.

use color_eyre::eyre::{bail, eyre, Result, WrapErr};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime};

struct Server {
    command: &'static str,
    args: &'static [&'static str],
    /// File extensions, with the name LSP has for the language
    languages: &'static [(&'static str, &'static str)],
}

const SERVERS: &[Server] = &[
    Server {
        command: "rust-analyzer",
        args: &[],
        languages: &[("rs", "rust")],
    },
    Server {
        command: "pyright-langserver",
        args: &["--stdio"],
        languages: &[("py", "python"), ("pyi", "python")],
    },
    Server {
        command: "clangd",
        args: &[],
        languages: &[
            ("c", "c"),
            ("h", "c"),
            ("cc", "cpp"),
            ("cpp", "cpp"),
            ("cxx", "cpp"),
            ("hh", "cpp"),
            ("hpp", "cpp"),
        ],
    },
];

/// How long a server may take for one answer.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);
/// A server that doesn't tell when it has read the project gets this long.
const LOADING: Duration = Duration::from_secs(10);
/// Error code: the project changed while the server was looking.
const CONTENT_MODIFIED: i64 = -32801;

fn server_for(file: &Path) -> Option<(&'static Server, &'static str)> {
    let extension = file.extension()?.to_str()?;
    SERVERS.iter().find_map(|server| {
        let (_, language) = server.languages.iter().find(|(e, _)| *e == extension)?;
        Some((server, *language))
    })
}

/// The command that looks up names in this file, if there is one for it.
pub fn server_name(file: &Path) -> Option<&'static str> {
    server_for(file).map(|(server, _)| server.command)
}

// ── Names on a line ──────────────────────────────────────────────────────────

/// Letters to choose a name with, easiest to reach first.
// shortcut: 26 names a line, use two letters if lines ever have more
pub const LABELS: &str = "asdfghjklqwertyuiopzxcvbnm";

/// Words that are never worth a letter, in any of the languages.
const KEYWORDS: &str = " and as async auto await bool break case char class const continue crate \
def default del do double elif else enum except extern false False finally float fn for from \
global if impl import in inline int is lambda let long loop match mod move mut None nonlocal not \
or pass pub raise ref return self Self short signed sizeof static struct super switch trait true \
True try type typedef union unsafe unsigned use void volatile where while with yield ";

#[derive(Debug, PartialEq, Eq)]
pub struct Name {
    pub word: String,
    /// Where it begins in the line, in bytes
    pub start: usize,
}

/// The names on a line that could have a definition.
pub fn names(line: &str) -> Vec<Name> {
    let other = |c: char| !c.is_alphanumeric() && c != '_';
    let mut names = Vec::new();
    let mut start = 0;
    for part in line.split_inclusive(other) {
        let word = part.trim_end_matches(other);
        if word.starts_with(|c: char| !c.is_numeric()) && !KEYWORDS.contains(&format!(" {word} ")) {
            names.push(Name {
                word: word.to_string(),
                start,
            });
        }
        start += part.len();
    }
    names.truncate(LABELS.len());
    names
}

// ── Asking without blocking the screen ───────────────────────────────────────

pub struct Question {
    pub file: PathBuf,
    pub text: String,
    /// 0-based
    pub line: usize,
    /// The line up to the name
    pub before: String,
    /// The project's files, to tell the server which ones have changed
    pub files: Vec<PathBuf>,
}

/// File and line of a definition, or None if there isn't one.
pub type Answer = Result<Option<(PathBuf, usize)>>;

/// The language servers of a worktree. Each starts with the first question to
/// it, and runs until stage-rs exits.
pub struct Lsp {
    root: PathBuf,
    servers: HashMap<&'static str, Sender<(u64, Question)>>,
    /// Every server gets a copy of the sender
    sender: Sender<(u64, Answer)>,
    answers: Receiver<(u64, Answer)>,
    last_id: u64,
}

impl Lsp {
    pub fn new(root: &Path) -> Self {
        let (sender, answers) = channel();
        Self {
            root: root.to_path_buf(),
            servers: HashMap::new(),
            sender,
            answers,
            last_id: 0,
        }
    }

    pub fn ask(&mut self, question: Question) {
        let Some((server, _)) = server_for(&question.file) else {
            return;
        };
        self.last_id += 1;
        let mut question = (self.last_id, question);
        if let Some(running) = self.servers.get(server.command) {
            match running.send(question) {
                Ok(()) => return,
                // It failed on an earlier question, so start it again
                Err(unsent) => question = unsent.0,
            }
        }
        let (sender, questions) = channel();
        let (root, answers) = (self.root.clone(), self.sender.clone());
        std::thread::spawn(move || serve(server, &root, question, &questions, &answers));
        self.servers.insert(server.command, sender);
    }

    /// The answer to the last question, if it arrives in time.
    pub fn answer(&self, wait: Duration) -> Option<Answer> {
        loop {
            let (id, answer) = self.answers.recv_timeout(wait).ok()?;
            if id == self.last_id {
                return Some(answer);
            }
        }
    }
}

/// Run a server and answer questions with it, until it fails.
fn serve(
    server: &Server,
    root: &Path,
    (mut id, mut question): (u64, Question),
    questions: &Receiver<(u64, Question)>,
    answers: &Sender<(u64, Answer)>,
) {
    let mut client = Client::start(server, root, &question.files);
    loop {
        let answer = match &mut client {
            Ok(client) => loop {
                match client.definition(&question) {
                    // Nothing yet. Meanwhile, the user may have asked for another name
                    Ok(None) if client.is_loading() => {
                        std::thread::sleep(Duration::from_millis(200));
                        if let Some(newer) = questions.try_iter().last() {
                            (id, question) = newer;
                        }
                    }
                    answer => break answer,
                }
            },
            Err(e) => Err(eyre!("{e}")),
        };
        let failed = answer.is_err();
        let _ = answers.send((id, answer));
        if failed {
            return;
        }
        match questions.recv() {
            Ok(next) => (id, question) = next,
            Err(_) => return,
        }
    }
}

// ── The protocol ─────────────────────────────────────────────────────────────

struct Client {
    name: &'static str,
    process: Child,
    stdin: ChildStdin,
    messages: Receiver<Value>,
    last_id: u64,
    started: Instant,
    /// Whether it has read the project. Only rust-analyzer tells.
    ready: Option<bool>,
    /// The files it knows, and when they were last changed
    seen: HashMap<PathBuf, SystemTime>,
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Client {
    fn start(server: &Server, root: &Path, files: &[PathBuf]) -> Result<Self> {
        let name = server.command;
        let seen = change_times(files);
        let mut process = Command::new(name)
            .args(server.args)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| match e.kind() {
                ErrorKind::NotFound => eyre!("{name} is not installed"),
                _ => eyre!("Cannot start {name}: {e}"),
            })?;
        let (Some(stdin), Some(stdout)) = (process.stdin.take(), process.stdout.take()) else {
            bail!("Cannot talk to {name}");
        };
        // Always read, or the server could get stuck on a full pipe
        let (sender, messages) = channel();
        std::thread::spawn(move || {
            let mut stdout = BufReader::new(stdout);
            while let Some(message) = read_message(&mut stdout) {
                if sender.send(message).is_err() {
                    break;
                }
            }
        });
        let mut client = Self {
            name,
            process,
            stdin,
            messages,
            last_id: 0,
            started: Instant::now(),
            ready: None,
            seen,
        };
        let root = to_uri(root);
        client.request(
            "initialize",
            json!({
                "processId": std::process::id(),
                "rootUri": root,
                "workspaceFolders": [{ "uri": root, "name": "stage-rs" }],
                "capabilities": { "experimental": { "serverStatusNotification": true } },
                // rust-analyzer would build the project to look for errors
                "initializationOptions": { "checkOnSave": false },
            }),
        )?;
        client.notify("initialized", json!({}))?;
        Ok(client)
    }

    fn definition(&mut self, question: &Question) -> Answer {
        self.tell_changes(&question.files)?;
        self.open(&question.file, &question.text)?;
        let mut answer = self.definition_in_open_file(question)?;
        // clangd remembers where things were, until it has read that file again
        if let (Some((file, _)), "clangd") = (&answer, self.name) {
            if let (true, Ok(text)) = (*file != question.file, std::fs::read_to_string(file)) {
                let file = file.clone();
                self.open(&file, &text)?;
                let symbols = json!({ "textDocument": { "uri": to_uri(&file) } });
                self.request("textDocument/documentSymbol", symbols)?;
                answer = self.definition_in_open_file(question)?;
                self.close(&file)?;
            }
        }
        self.close(&question.file)?;
        Ok(answer)
    }

    fn definition_in_open_file(&mut self, question: &Question) -> Answer {
        let position = json!({
            "textDocument": { "uri": to_uri(&question.file) },
            "position": {
                "line": question.line,
                "character": question.before.encode_utf16().count(),
            },
        });
        loop {
            let reply = self.request("textDocument/definition", position.clone())?;
            let error = &reply["error"];
            if error["code"] == CONTENT_MODIFIED {
                continue;
            }
            if !error.is_null() && !self.is_loading() {
                bail!("{}: {}", self.name, error["message"]);
            }
            return Ok(first_location(&reply["result"]));
        }
    }

    /// No answer means nothing while the server still reads the project.
    fn is_loading(&self) -> bool {
        match self.ready {
            Some(ready) => !ready,
            None => self.started.elapsed() < LOADING,
        }
    }

    fn open(&mut self, file: &Path, text: &str) -> Result<()> {
        let language = server_for(file).map_or("", |(_, language)| language);
        let document =
            json!({ "uri": to_uri(file), "languageId": language, "version": 1, "text": text });
        self.notify("textDocument/didOpen", json!({ "textDocument": document }))
    }

    fn close(&mut self, file: &Path) -> Result<()> {
        let document = json!({ "uri": to_uri(file) });
        self.notify("textDocument/didClose", json!({ "textDocument": document }))
    }

    /// Agents change files while the server runs.
    fn tell_changes(&mut self, files: &[PathBuf]) -> Result<()> {
        const CREATED: u8 = 1;
        const CHANGED: u8 = 2;
        const DELETED: u8 = 3;
        let now = change_times(files);
        let mut changes = Vec::new();
        for (file, time) in &now {
            match self.seen.get(file) {
                Some(seen) if seen == time => {}
                Some(_) => changes.push(json!({ "uri": to_uri(file), "type": CHANGED })),
                None => changes.push(json!({ "uri": to_uri(file), "type": CREATED })),
            }
        }
        for file in self.seen.keys().filter(|file| !now.contains_key(*file)) {
            changes.push(json!({ "uri": to_uri(file), "type": DELETED }));
        }
        self.seen = now;
        if changes.is_empty() {
            return Ok(());
        }
        let changes = json!({ "changes": changes });
        self.notify("workspace/didChangeWatchedFiles", changes)
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<()> {
        self.send(json!({ "jsonrpc": "2.0", "method": method, "params": params }))
    }

    /// Send a request and wait for its reply, which holds a result or an error.
    fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        self.last_id += 1;
        let id = self.last_id;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))?;
        let deadline = Instant::now() + ANSWER_TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let message = match self.messages.recv_timeout(left) {
                Ok(message) => message,
                Err(RecvTimeoutError::Timeout) => bail!("{} does not answer", self.name),
                Err(RecvTimeoutError::Disconnected) => {
                    bail!("{0} stopped (does `{0}` work in a terminal?)", self.name)
                }
            };
            if message["method"] == "experimental/serverStatus" {
                self.ready = message["params"]["quiescent"].as_bool();
            } else if message["method"].is_null() {
                if message["id"] == id {
                    return Ok(message);
                }
            } else if !message["id"].is_null() {
                // A question from the server. It may wait for an answer
                self.send(json!({ "jsonrpc": "2.0", "id": message["id"], "result": null }))?;
            }
        }
    }

    fn send(&mut self, message: Value) -> Result<()> {
        let body = message.to_string();
        write!(self.stdin, "Content-Length: {}\r\n\r\n{body}", body.len())
            .and_then(|()| self.stdin.flush())
            .wrap_err_with(|| format!("{} stopped", self.name))
    }
}

/// None when the server has exited.
fn read_message(input: &mut impl BufRead) -> Option<Value> {
    let mut length = 0;
    loop {
        let mut header = String::new();
        if input.read_line(&mut header).ok()? == 0 {
            return None;
        }
        match header.trim().split_once(':') {
            Some((key, value)) if key.eq_ignore_ascii_case("content-length") => {
                length = value.trim().parse().ok()?;
            }
            Some(_) => {}
            None => break,
        }
    }
    let mut body = vec![0; length];
    input.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

/// Servers answer with a location, or a list of them.
// shortcut: takes the first of several, show a list if that is often the wrong one
fn first_location(result: &Value) -> Option<(PathBuf, usize)> {
    let location = result.get(0).unwrap_or(result);
    let line = location["range"]["start"]["line"].as_u64()?;
    Some((from_uri(location["uri"].as_str()?)?, line as usize + 1))
}

fn change_times(files: &[PathBuf]) -> HashMap<PathBuf, SystemTime> {
    let time = |file: &PathBuf| std::fs::metadata(file)?.modified();
    files
        .iter()
        .filter_map(|file| Some((file.clone(), time(file).ok()?)))
        .collect()
}

fn to_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

fn from_uri(uri: &str) -> Option<PathBuf> {
    let mut path = Vec::new();
    let mut bytes = uri.strip_prefix("file://")?.bytes();
    while let Some(byte) = bytes.next() {
        path.push(match byte {
            b'%' => {
                let hex = [bytes.next()?, bytes.next()?];
                u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?
            }
            _ => byte,
        });
    }
    Some(std::ffi::OsString::from_vec(path).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_names_skips_keywords_and_numbers() {
        let line = "\tlet größe = self.count(2, x_1);";
        let names = names(line);
        let words: Vec<_> = names.iter().map(|n| n.word.as_str()).collect();
        assert_eq!(words, ["größe", "count", "x_1"]);
        for name in &names {
            assert!(line[name.start..].starts_with(&name.word));
        }
    }

    #[test]
    fn test_uri_round_trip() {
        let path = Path::new("/tmp/a b/å#%.rs");
        assert_eq!(to_uri(path), "file:///tmp/a%20b/%C3%A5%23%25.rs");
        assert_eq!(from_uri(&to_uri(path)).as_deref(), Some(path));
        assert_eq!(from_uri("untitled:x"), None);
    }

    fn ask(server: &Server, root: &Path) -> Answer {
        let question = Question {
            file: root.join("a.rs"),
            text: "å(b)".into(),
            line: 0,
            before: "å🦀(".into(),
            files: Vec::new(),
        };
        // Without a sender, the server stops after this question
        let questions = channel().1;
        let (sender, answers) = channel();
        serve(server, root, (7, question), &questions, &sender);
        let (id, answer) = answers.recv().unwrap();
        assert_eq!(id, 7);
        answer
    }

    /// The replies are written up front, since the IDs are known.
    #[test]
    fn test_ask_a_server() {
        const REPLIES: &str = r#"
            say() { printf 'Content-Length: %s\r\n\r\n%s' "${#1}" "$1"; }
            say '{"id":1,"result":{}}'
            say '{"id":"q","method":"workspace/configuration"}'
            say '{"method":"window/logMessage","params":{}}'
            say '{"id":2,"error":{"code":-32801,"message":"content modified"}}'
            say '{"id":3,"result":[{"uri":"file:///x%20y.rs","range":{"start":{"line":4}}}]}'
            cat > sent"#;
        const FAKE: Server = Server {
            command: "sh",
            args: &["-c", REPLIES],
            languages: &[],
        };
        let root = tempfile::TempDir::new().unwrap();
        let answer = ask(&FAKE, root.path()).unwrap();
        assert_eq!(answer, Some(("/x y.rs".into(), 5)));
    }

    #[test]
    fn test_server_that_is_missing_or_stops() {
        let root = tempfile::TempDir::new().unwrap();
        let server = |command| Server {
            command,
            args: &[],
            languages: &[],
        };
        let missing = ask(&server("no-such-server"), root.path()).unwrap_err();
        assert_eq!(missing.to_string(), "no-such-server is not installed");
        let stops = ask(&server("true"), root.path()).unwrap_err().to_string();
        assert!(stops.starts_with("true stopped"), "{stops}");
    }
}
