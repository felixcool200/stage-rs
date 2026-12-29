//! Definitions, references, and descriptions of names, from the language's own
//! server. This is the small part of the Language Server Protocol that takes;
//! stage-rs never edits, so it needs little else.

use crate::git;
use color_eyre::eyre::{bail, eyre, Result, WrapErr};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

struct Server {
    command: &'static str,
    args: &'static [&'static str],
    /// File extensions, with the name LSP has for the language
    languages: &'static [(&'static str, &'static str)],
    /// Words that are never worth a letter
    keywords: &'static str,
}

const SERVERS: &[Server] = &[
    Server {
        command: "rust-analyzer",
        args: &[],
        languages: &[("rs", "rust")],
        keywords: "as async await bool break char const continue crate else enum extern false fn \
                   for if impl in let loop match mod move mut pub ref return self Self static \
                   struct super trait true type unsafe use where while",
    },
    Server {
        command: "pyright-langserver",
        args: &["--stdio"],
        languages: &[("py", "python"), ("pyi", "python")],
        keywords: "and as async await bool break class continue def del elif else except False \
                   finally float for from global if import in int is lambda None nonlocal not or \
                   pass raise return self True try while with yield",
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
        keywords: "auto bool break case char class const continue default do double else enum \
                   extern false float for if inline int long return short signed sizeof static \
                   struct switch true try typedef union unsigned void volatile while",
    },
];

/// How long a server may take for one answer.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);
/// A server that doesn't tell when it has read the project gets this long.
const LOADING: Duration = Duration::from_secs(10);
/// How long to wait before asking again, or checking for a newer question.
const PAUSE: Duration = Duration::from_millis(100);
/// clangd parses files side by side, but each takes memory while it is open.
const FILES_AT_ONCE: usize = 4;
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

#[derive(Debug, PartialEq, Eq)]
pub struct Name {
    pub word: String,
    /// Where it begins in the line, in bytes
    pub start: usize,
}

/// The names on a line of `file` that could have a definition.
pub fn names(file: &Path, line: &str) -> Vec<Name> {
    let keywords = server_for(file).map_or("", |(server, _)| server.keywords);
    let is_keyword = |word| keywords.split(' ').any(|keyword| keyword == word);
    let other = |c: char| !c.is_alphanumeric() && c != '_';
    let mut names = Vec::new();
    let mut start = 0;
    for part in line.split_inclusive(other) {
        let word = part.trim_end_matches(other);
        if word.starts_with(|c: char| !c.is_numeric()) && !is_keyword(word) {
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

/// What to find out about a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lookup {
    Definition,
    References,
    /// Its type and documentation
    Hover,
}

pub struct Question {
    pub lookup: Lookup,
    pub file: PathBuf,
    pub text: String,
    /// 0-based
    pub line: usize,
    /// The line up to the name
    pub before: String,
    pub name: String,
    /// The project's files, to tell the server which ones have changed
    pub files: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub file: PathBuf,
    /// Counted from 1
    pub line: usize,
    /// The function or type around a use, such as "impl App › update", or empty
    pub scope: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    Definition(Vec<Location>),
    Uses(Vec<Location>),
    /// Some of the uses again, with the scope they are in
    Scopes(Vec<Location>),
    Hover(String),
    /// The lines with a text, and all lines of the files they are in, by path
    Lines(Vec<Location>, HashMap<String, Vec<String>>),
}

/// What was found, or why the server couldn't tell.
pub type Answer = Result<Found, String>;

/// The language servers of a worktree. Each starts when a file in its language
/// is read, and runs until stage-rs exits.
pub struct Lsp {
    root: PathBuf,
    servers: HashMap<&'static str, Sender<(u64, Question)>>,
    /// Every server gets a copy of the sender
    sender: Sender<(u64, Answer)>,
    answers: Receiver<(u64, Answer)>,
    /// Shared with work in the background, which stops when it is old
    last_id: Arc<AtomicU64>,
}

impl Lsp {
    pub fn new(root: &Path) -> Self {
        let (sender, answers) = channel();
        Self {
            root: root.to_path_buf(),
            servers: HashMap::new(),
            sender,
            answers,
            last_id: Arc::default(),
        }
    }

    /// Any answer that is still to come is not wanted any more.
    pub fn cancel(&mut self) -> u64 {
        self.last_id.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Whether there is nothing to start for this file: its server was started
    /// before, or there is none.
    pub fn is_started(&self, file: &Path) -> bool {
        server_for(file).is_none_or(|(server, _)| self.servers.contains_key(server.command))
    }

    /// Do other slow work in the background. It counts as the last question, and
    /// is told when it is old.
    pub fn run(&mut self, work: impl FnOnce(&(dyn Fn() -> bool + Sync)) -> Found + Send + 'static) {
        let (id, answers) = (self.cancel(), self.sender.clone());
        let last_id = self.last_id.clone();
        std::thread::spawn(move || {
            let found = work(&|| last_id.load(Ordering::Relaxed) != id);
            answers.send((id, Ok(found)))
        });
    }

    pub fn ask(&mut self, question: Question) {
        let Some((server, _)) = server_for(&question.file) else {
            return;
        };
        let mut question = (self.cancel(), question);
        if let Some(running) = self.servers.get(server.command) {
            match running.send(question) {
                Ok(()) => return,
                // It failed on an earlier question, so start it again
                Err(unsent) => question = unsent.0,
            }
        }
        self.start(&question.1.file, question.1.files.clone());
        let _ = self.servers[server.command].send(question);
    }

    /// Start the server for a file. If that fails, the first question tells.
    pub fn start(&mut self, file: &Path, files: Vec<PathBuf>) {
        let Some((server, _)) = server_for(file) else {
            return;
        };
        let (sender, questions) = channel();
        let (root, answers) = (self.root.clone(), self.sender.clone());
        std::thread::spawn(move || serve(server, &root, &files, &questions, &answers));
        self.servers.insert(server.command, sender);
    }

    /// The answer to the last question, if it arrives in time. After a list of
    /// uses come more answers, which add the scopes.
    pub fn answer(&self, wait: Duration) -> Option<Answer> {
        loop {
            let (id, answer) = self.answers.recv_timeout(wait).ok()?;
            if id == self.last_id.load(Ordering::Relaxed) {
                return Some(answer);
            }
        }
    }
}

/// Run a server and answer questions with it, until it fails.
fn serve(
    server: &Server,
    root: &Path,
    files: &[PathBuf],
    questions: &Receiver<(u64, Question)>,
    answers: &Sender<(u64, Answer)>,
) {
    let send = |id, answer| {
        let _ = answers.send((id, answer));
    };
    let mut client = match Client::start(server, root, files, questions) {
        Ok(client) => client,
        Err(e) => {
            if let Ok((id, _)) = questions.recv() {
                send(id, Err(e.to_string()));
            }
            return;
        }
    };
    let mut started = client.initialize(root);
    while let Some((id, question)) = client.next_question() {
        let answered = std::mem::replace(&mut started, Ok(()))
            .and_then(|()| client.answer(&question, &|answer| send(id, answer)));
        if let Err(e) = answered {
            // It can't answer a question that arrived meanwhile either
            client.has_newer_question();
            let id = client.newer.take().map_or(id, |(id, _)| id);
            return send(id, Err(e.to_string()));
        }
    }
}

// ── The protocol ─────────────────────────────────────────────────────────────

struct Client<'a> {
    name: &'static str,
    process: Child,
    stdin: ChildStdin,
    messages: Receiver<Value>,
    questions: &'a Receiver<(u64, Question)>,
    /// A question that arrived while another one was being answered
    newer: Option<(u64, Question)>,
    last_id: u64,
    started: Instant,
    /// Whether it has read the project. Only rust-analyzer tells.
    ready: Option<bool>,
    /// The files it knows, and when they were last changed
    seen: HashMap<PathBuf, SystemTime>,
    /// The files that were opened, so that it has certainly read them
    read: HashSet<PathBuf>,
}

impl Drop for Client<'_> {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl<'a> Client<'a> {
    fn start(
        server: &Server,
        root: &Path,
        files: &[PathBuf],
        questions: &'a Receiver<(u64, Question)>,
    ) -> Result<Self> {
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
        Ok(Self {
            name,
            process,
            stdin,
            messages,
            questions,
            newer: None,
            last_id: 0,
            started: Instant::now(),
            ready: None,
            seen,
            read: HashSet::new(),
        })
    }

    fn initialize(&mut self, root: &Path) -> Result<()> {
        let root = to_uri(root);
        let request = self.request(
            "initialize",
            json!({
                "processId": std::process::id(),
                "rootUri": root,
                "workspaceFolders": [{ "uri": root, "name": "stage-rs" }],
                "capabilities": {
                    "experimental": { "serverStatusNotification": true },
                    "textDocument": {
                        "documentSymbol": { "hierarchicalDocumentSymbolSupport": true },
                        "hover": { "contentFormat": ["markdown"] },
                    },
                },
                // rust-analyzer would build the project to look for errors, and
                // tell the size of everything
                "initializationOptions": {
                    "checkOnSave": false,
                    "hover": {
                        "memoryLayout": { "enable": false },
                        "dropGlue": { "enable": false },
                    },
                },
            }),
        )?;
        if self.reply(request, ANSWER_TIMEOUT)?.is_none() {
            bail!("{} does not answer", self.name);
        }
        self.notify("initialized", json!({}))
    }

    /// Answer a question. An error here means that the server is gone.
    fn answer(&mut self, question: &Question, send: &dyn Fn(Answer)) -> Result<()> {
        self.tell_changes(&question.files)?;
        let started = Instant::now();
        loop {
            let reply = self.look_up(question)?;
            let error = &reply["error"];
            let mut found = locations(&reply["result"]);
            let text = hover_text(&reply["result"]["contents"]);
            let is_references = question.lookup == Lookup::References;
            if is_references && self.name == "clangd" {
                let has_time = started.elapsed() < ANSWER_TIMEOUT;
                if has_time && self.read_mentions(&question.name, &found)? {
                    continue;
                }
                self.drop_old_uses(&question.name, &mut found);
            }
            let wait = if error["code"] == CONTENT_MODIFIED {
                true
            } else if found.is_empty() && text.is_empty() {
                // Nothing means little while the server still reads the project
                self.is_loading()
            } else {
                // rust-analyzer tells what it has found so far
                question.lookup != Lookup::Definition && self.ready == Some(false)
            };
            if !wait || self.has_newer_question() {
                if let Some(message) = error["message"].as_str() {
                    send(Err(format!("{}: {message}", self.name)));
                    return Ok(());
                }
                match question.lookup {
                    Lookup::Definition => send(Ok(Found::Definition(found))),
                    Lookup::Hover => send(Ok(Found::Hover(text))),
                    Lookup::References => {
                        send(Ok(Found::Uses(found.clone())));
                        self.find_scopes(&found, send)?;
                    }
                }
                return Ok(());
            }
            std::thread::sleep(PAUSE);
        }
    }

    /// Ask the server once. Gives up when the user asks for something else: all
    /// uses of a name like `String` can take minutes to find.
    fn look_up(&mut self, question: &Question) -> Result<Value> {
        self.open(&question.file, &question.text)?;
        let method = match question.lookup {
            Lookup::Definition => "textDocument/definition",
            Lookup::References => "textDocument/references",
            Lookup::Hover => "textDocument/hover",
        };
        let request = self.request(
            method,
            json!({
                "textDocument": { "uri": to_uri(&question.file) },
                "position": {
                    "line": question.line,
                    "character": question.before.encode_utf16().count(),
                },
                "context": { "includeDeclaration": false },
            }),
        )?;
        let asked = Instant::now();
        let reply = loop {
            if let Some(reply) = self.reply(request, PAUSE)? {
                break reply;
            }
            if asked.elapsed() > ANSWER_TIMEOUT || self.has_newer_question() {
                self.notify("$/cancelRequest", json!({ "id": request }))?;
                break json!({ "error": { "message": "this takes too long to find" } });
            }
        };
        self.close(&question.file)?;
        Ok(reply)
    }

    /// Tell which functions the uses in the project are in, file by file. The
    /// list is shown before this, since clangd has to parse each file.
    fn find_scopes(&mut self, found: &[Location], send: &dyn Fn(Answer)) -> Result<()> {
        let mut files: Vec<&PathBuf> = found.iter().map(|at| &at.file).collect();
        files.retain(|file| self.seen.contains_key(*file));
        files.sort();
        files.dedup();
        self.read_symbols(&files, &mut |file, symbols| {
            let uses = found.iter().filter(|at| at.file == *file);
            let uses = uses.map(|at| Location {
                scope: scope(symbols, at.line),
                ..at.clone()
            });
            send(Ok(Found::Scopes(uses.collect())));
        })?;
        Ok(())
    }

    /// Open files and ask for their functions and types, a few at a time. False
    /// if it stopped early, for a newer question or because it took too long.
    fn read_symbols(
        &mut self,
        files: &[&PathBuf],
        done: &mut dyn FnMut(&PathBuf, &Value),
    ) -> Result<bool> {
        let mut files = files.iter();
        let mut asked = HashMap::new();
        let started = Instant::now();
        loop {
            while asked.len() < FILES_AT_ONCE {
                let Some(file) = files.next() else { break };
                if let Ok(text) = git::read_text(file) {
                    self.open(file, &text)?;
                    let document = json!({ "textDocument": { "uri": to_uri(file) } });
                    let request = self.request("textDocument/documentSymbol", document)?;
                    asked.insert(request, *file);
                }
            }
            if asked.is_empty() {
                return Ok(true);
            }
            if started.elapsed() > ANSWER_TIMEOUT || self.has_newer_question() {
                asked.values().try_for_each(|file| self.close(file))?;
                return Ok(false);
            }
            let reply = self.next_reply(PAUSE)?.unwrap_or_default();
            if let Some(file) = reply["id"].as_u64().and_then(|id| asked.remove(&id)) {
                self.close(file)?;
                self.read.insert(file.clone());
                done(file, &reply["result"]);
            }
        }
    }

    /// Wait for a question. None when stage-rs exits.
    fn next_question(&mut self) -> Option<(u64, Question)> {
        loop {
            if self.newer.is_some() {
                return self.newer.take();
            }
            match self.questions.recv_timeout(PAUSE) {
                Ok(question) => return Some(question),
                Err(RecvTimeoutError::Disconnected) => return None,
                // The server has questions too, and may read the project only
                // after an answer. If it stopped, the next question tells.
                Err(RecvTimeoutError::Timeout) => drop(self.next_reply(Duration::ZERO)),
            }
        }
    }

    fn has_newer_question(&mut self) -> bool {
        if let Some(newest) = self.questions.try_iter().last() {
            self.newer = Some(newest);
        }
        self.newer.is_some()
    }

    fn is_loading(&self) -> bool {
        match self.ready {
            Some(ready) => !ready,
            None => self.started.elapsed() < LOADING,
        }
    }

    /// clangd only knows the uses in files it has read, and it reads the project
    /// when the computer has nothing else to do. So let it read the files that
    /// mention the name but have no use in the answer. True if there were any.
    fn read_mentions(&mut self, name: &str, found: &[Location]) -> Result<bool> {
        let mut files: Vec<PathBuf> = self.seen.keys().cloned().collect();
        files.retain(|file| {
            server_name(file) == Some("clangd")
                && !self.read.contains(file)
                && !found.iter().any(|at| at.file == *file)
                && mentions(file, name)
        });
        // Only some, since it may have found the uses in the others by then
        let files: Vec<&PathBuf> = files.iter().take(2 * FILES_AT_ONCE).collect();
        Ok(!files.is_empty() && self.read_symbols(&files, &mut |_, _| {})?)
    }

    /// clangd still tells the old uses in a changed file if there are none left,
    /// or if the file is gone.
    fn drop_old_uses(&self, name: &str, found: &mut Vec<Location>) {
        let mut files: Vec<PathBuf> = found.iter().map(|at| at.file.clone()).collect();
        files.sort();
        files.dedup();
        files.retain(|f| (self.read.contains(f) || !f.exists()) && !mentions(f, name));
        found.retain(|at| !files.contains(&at.file));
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
        let is_changed = |(file, time): &(&PathBuf, _)| self.seen.get(*file) != Some(*time);
        let changed: Vec<&PathBuf> = now.iter().filter(is_changed).map(|(f, _)| f).collect();
        if self.name == "clangd" {
            // It remembers what was in a file until the file is opened again
            let mut sources = changed.clone();
            sources.retain(|file| server_name(file) == Some("clangd"));
            let mut read = Vec::new();
            if !self.read_symbols(&sources, &mut |file, _| read.push(file.clone()))? {
                // Go on with the others at the next question
                self.seen
                    .extend(read.into_iter().map(|f| (f.clone(), now[&f])));
                return Ok(());
            }
        }
        let mut changes = Vec::new();
        for file in changed {
            let is_known = self.seen.contains_key(file);
            let change = if is_known { CHANGED } else { CREATED };
            changes.push(json!({ "uri": to_uri(file), "type": change }));
        }
        for file in self.seen.keys().filter(|file| !now.contains_key(*file)) {
            changes.push(json!({ "uri": to_uri(file), "type": DELETED }));
        }
        self.seen = now;
        if changes.is_empty() {
            return Ok(());
        }
        let same_files = changes.iter().all(|c| c["type"] == CHANGED);
        let changes = json!({ "changes": changes });
        self.notify("workspace/didChangeWatchedFiles", changes)?;
        if !same_files && self.name == "pyright-langserver" {
            // It looks for new files a moment later (0.3 s when measured)
            std::thread::sleep(Duration::from_millis(500));
        }
        Ok(())
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<()> {
        self.send(json!({ "jsonrpc": "2.0", "method": method, "params": params }))
    }

    /// Send a request, and return its ID.
    fn request(&mut self, method: &str, params: Value) -> Result<u64> {
        self.last_id += 1;
        let id = self.last_id;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))?;
        Ok(id)
    }

    /// The reply to a request, which holds a result or an error. None if it
    /// doesn't arrive in time.
    fn reply(&mut self, request: u64, wait: Duration) -> Result<Option<Value>> {
        let deadline = Instant::now() + wait;
        while let Some(reply) =
            self.next_reply(deadline.saturating_duration_since(Instant::now()))?
        {
            if reply["id"] == request {
                return Ok(Some(reply));
            }
        }
        Ok(None)
    }

    /// The next reply to any request, if one arrives in time.
    fn next_reply(&mut self, wait: Duration) -> Result<Option<Value>> {
        let deadline = Instant::now() + wait;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let message = match self.messages.recv_timeout(left) {
                Ok(message) => message,
                Err(RecvTimeoutError::Timeout) => return Ok(None),
                Err(RecvTimeoutError::Disconnected) => {
                    bail!("{0} stopped (does `{0}` work in a terminal?)", self.name)
                }
            };
            if message["method"] == "experimental/serverStatus" {
                self.ready = message["params"]["quiescent"].as_bool();
            } else if message["method"].is_null() {
                return Ok(Some(message));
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

/// Servers answer with a location, a list of them, or null.
fn locations(result: &Value) -> Vec<Location> {
    let location = |value: &Value| {
        let line = value["range"]["start"]["line"].as_u64()?;
        Some(Location {
            file: from_uri(value["uri"].as_str()?)?,
            line: line as usize + 1,
            scope: String::new(),
        })
    };
    match result {
        Value::Array(list) => list.iter().filter_map(location).collect(),
        one => location(one).into_iter().collect(),
    }
}

/// Servers describe a name with a text in Markdown, an object that holds one, or
/// a list of either. Code can also be an object with its language.
fn hover_text(contents: &Value) -> String {
    match contents {
        Value::Array(parts) => {
            let parts: Vec<String> = parts.iter().map(hover_text).collect();
            parts.join("\n\n")
        }
        Value::String(text) => text.clone(),
        other => {
            let text = other["value"].as_str().unwrap_or_default();
            match other["language"].as_str() {
                Some(language) => format!("```{language}\n{text}\n```"),
                None => text.to_string(),
            }
        }
    }
}

fn mentions(file: &Path, name: &str) -> bool {
    let is_other = |c: char| !c.is_alphanumeric() && c != '_';
    git::read_text(file).is_ok_and(|text| text.split(is_other).any(|word| word == name))
}

/// The functions and types around a line, outermost first. A constant counts if
/// the line is inside it, such as in a table, but a function's variables don't.
fn scope(symbols: &Value, line: usize) -> String {
    const FUNCTIONS: [u64; 3] = [6, 9, 12];
    // Module, namespace, class, enum, interface, struct, and an impl in Rust
    const TYPES: [u64; 7] = [2, 3, 5, 10, 11, 23, 19];
    let mut names = Vec::new();
    let mut in_function = false;
    let mut level = symbols;
    loop {
        let is_around = |symbol: &&Value| {
            let edge = |edge: &str| symbol["range"][edge]["line"].as_u64();
            let (Some(start), Some(end)) = (edge("start"), edge("end")) else {
                return false;
            };
            let kind = symbol["kind"].as_u64().unwrap_or_default();
            let (start, end) = (start as usize + 1, end as usize + 1);
            let counts = FUNCTIONS.contains(&kind) || TYPES.contains(&kind);
            (start..=end).contains(&line) && (counts || !in_function && start < line)
        };
        let Some(symbol) = level.as_array().and_then(|l| l.iter().find(is_around)) else {
            return names.join(" › ");
        };
        names.extend(symbol["name"].as_str());
        in_function = symbol["kind"]
            .as_u64()
            .is_some_and(|k| FUNCTIONS.contains(&k));
        level = &symbol["children"];
    }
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
        let names = names(Path::new("a.rs"), line);
        let words: Vec<_> = names.iter().map(|n| n.word.as_str()).collect();
        assert_eq!(words, ["größe", "count", "x_1"]);
        for name in &names {
            assert!(line[name.start..].starts_with(&name.word));
        }

        // Each language has its own keywords
        for (file, line, expected) in [
            (
                "a.rs",
                "fn default() { from(x) }",
                &["default", "from", "x"][..],
            ),
            ("a.py", "from re import match", &["re", "match"]),
            ("a.c", "default: from(match);", &["from", "match"]),
        ] {
            let names = super::names(Path::new(file), line);
            let words: Vec<_> = names.iter().map(|n| n.word.as_str()).collect();
            assert_eq!(words, expected);
        }
    }

    #[test]
    fn test_uri_round_trip() {
        let path = Path::new("/tmp/a b/å#%.rs");
        assert_eq!(to_uri(path), "file:///tmp/a%20b/%C3%A5%23%25.rs");
        assert_eq!(from_uri(&to_uri(path)).as_deref(), Some(path));
        assert_eq!(from_uri("untitled:x"), None);
    }

    const ANSWER: &str = r#"
        say() { printf 'Content-Length: %s\r\n\r\n%s' "${#1}" "$1"; }
        while read -r header; do
            size=${header#*: }
            read -r blank
            body=$(head -c "${size%?}")
            printf '%s\n' "$body" >> sent
            case $body in
                *'"initialized"'*)
                    say '{"id":"w","method":"client/registerCapability"}'
                    continue ;;
                *'"id":'*'"method":'*) n=$((n + 1)) ;;
                *) continue ;;
            esac
            case $n in
            1)  say '{"id":"q","method":"workspace/configuration"}'
                say '{"method":"window/logMessage","params":{}}'
                say '{"id":1,"result":{}}' ;;
            2)  say '{"id":2,"error":{"code":-32801,"message":"content modified"}}' ;;
            3)  # Incomplete, since the project is still being read
                say '{"method":"experimental/serverStatus","params":{"quiescent":false}}'
                say '{"id":3,"result":[{"uri":"file:///x%20y.rs","range":{"start":{"line":4}}}]}' ;;
            4)  say '{"method":"experimental/serverStatus","params":{"quiescent":true}}'
                say '{"id":4,"result":[{"uri":"file:///x%20y.rs","range":{"start":{"line":4}}},
                    {"uri":"file://'"$PWD"'/a.rs","range":{"start":{"line":2}}}]}' ;;
            5)  say '{"id":5,"result":[{"name":"f","kind":12,
                    "range":{"start":{"line":2},"end":{"line":3}}}]}' ;;
            6)  say '{"id":6,"result":{"uri":"file:///z.rs","range":{"start":{"line":0}}}}' ;;
            7)  say '{"id":7,"result":{"contents":{"kind":"plaintext","value":"fn b()\n\nDocs"}}}' ;;
            esac
        done"#;
    /// Answers one request after the other, and keeps what it receives.
    const FAKE: Server = Server {
        command: "sh",
        args: &["-c", ANSWER],
        languages: &[],
        keywords: "",
    };

    fn location(file: &Path, line: usize, scope: &str) -> Location {
        Location {
            file: file.into(),
            line,
            scope: scope.into(),
        }
    }

    fn question(lookup: Lookup, root: &Path) -> Question {
        Question {
            lookup,
            file: root.join("a.rs"),
            text: "å(b)".into(),
            line: 0,
            before: "å🦀(".into(),
            name: "b".into(),
            files: vec![root.join("a.rs")],
        }
    }

    #[test]
    fn test_ask_a_server() {
        let root = tempfile::TempDir::new().unwrap();
        let file = root.path().join("a.rs");
        std::fs::write(&file, "").unwrap();
        let (ask, questions) = channel();
        let (sender, answers) = channel();
        std::thread::scope(|threads| {
            let (folder, files, sender) = (root.path(), [file.clone()], &sender);
            threads.spawn(move || serve(&FAKE, folder, &files, &questions, sender));
            // Started early, it can ask something before there is a question
            let deadline = Instant::now() + Duration::from_secs(20);
            let is_answered = || {
                let sent = std::fs::read_to_string(root.path().join("sent"));
                sent.is_ok_and(|sent| sent.contains(r#""id":"w""#))
            };
            while !is_answered() && Instant::now() < deadline {
                std::thread::yield_now();
            }
            assert!(is_answered());
            ask.send((1, question(Lookup::References, root.path())))
                .unwrap();

            // First the uses, then the scopes of those in the project
            let library = location(Path::new("/x y.rs"), 5, "");
            let found = vec![library, location(&file, 3, "")];
            assert_eq!(answers.recv().unwrap(), (1, Ok(Found::Uses(found))));
            let scopes = vec![location(&file, 3, "f")];
            assert_eq!(answers.recv().unwrap(), (1, Ok(Found::Scopes(scopes))));

            // The agent changes a file before the next question
            let later = SystemTime::now() + Duration::from_secs(5);
            let changed = std::fs::File::options().append(true).open(&file).unwrap();
            changed.set_modified(later).unwrap();
            ask.send((2, question(Lookup::Definition, root.path())))
                .unwrap();
            let definition = vec![location(Path::new("/z.rs"), 1, "")];
            assert_eq!(
                answers.recv().unwrap(),
                (2, Ok(Found::Definition(definition)))
            );

            ask.send((3, question(Lookup::Hover, root.path()))).unwrap();
            let text = Found::Hover("fn b()\n\nDocs".into());
            assert_eq!(answers.recv().unwrap(), (3, Ok(text)));
            drop(ask);
        });

        let sent = std::fs::read_to_string(root.path().join("sent")).unwrap();
        let sent = |method: &str| -> Vec<Value> {
            let messages = sent
                .lines()
                .map(|l| serde_json::from_str::<Value>(l).unwrap());
            let messages = messages.filter(|m| m["method"] == method);
            messages.map(|mut m| m["params"].take()).collect()
        };
        let asked = &sent("textDocument/references")[0];
        // Counted in UTF-16: the crab takes two
        assert_eq!(asked["position"], json!({ "line": 0, "character": 4 }));
        assert_eq!(asked["context"], json!({ "includeDeclaration": false }));
        assert_eq!(sent("textDocument/definition").len(), 1);
        let changes = json!({ "changes": [{ "uri": to_uri(&file), "type": 2 }] });
        assert_eq!(sent("workspace/didChangeWatchedFiles"), [changes]);
    }

    /// clangd reads the project too late, and remembers uses for too long.
    #[test]
    fn test_uses_are_complete_and_not_old() {
        let root = tempfile::TempDir::new().unwrap();
        let file = |name: &str, text: &str| {
            let file = root.path().join(name);
            std::fs::write(&file, text).unwrap();
            file
        };
        let found = file("found.cpp", "f();");
        let missed = file("missed.cpp", "x = f(1);");
        let files = [
            found.clone(),
            missed.clone(),
            file("other.cpp", "f2(); my_f();"),
            file("notes.txt", "f"),
        ];
        let (_ask, questions) = channel();
        let mut client = Client::start(&FAKE, root.path(), &files, &questions).unwrap();
        let mut uses = vec![location(&found, 1, "")];
        assert!(client.read_mentions("f", &uses).unwrap());
        assert_eq!(client.read, HashSet::from([missed.clone()]));
        assert!(!client.read_mentions("f", &uses).unwrap());

        uses.push(location(&missed, 1, ""));
        client.drop_old_uses("f", &mut uses);
        assert_eq!(uses.len(), 2);
        file("missed.cpp", "x = 1;");
        uses.push(location(&root.path().join("deleted.cpp"), 1, ""));
        client.drop_old_uses("f", &mut uses);
        assert_eq!(uses, [location(&found, 1, "")]);
    }

    #[test]
    fn test_hover_text() {
        let part = json!({ "language": "c", "value": "int f()" });
        let code = "```c\nint f()\n```";
        assert_eq!(
            hover_text(&json!([part, "Docs"])),
            format!("{code}\n\nDocs")
        );
        let markdown = json!({ "kind": "markdown", "value": code });
        assert_eq!(hover_text(&markdown), code);
        assert_eq!(hover_text(&Value::Null), "");
    }

    #[test]
    fn test_scope() {
        let symbol = |name: &str, kind: u64, lines: [usize; 2], children: Value| {
            let [start, end] = lines.map(|line| json!({ "line": line - 1 }));
            let range = json!({ "start": start, "end": end });
            json!({ "name": name, "kind": kind, "range": range, "children": children })
        };
        let local = symbol("local", 13, [5, 7], json!([]));
        let method = symbol("run", 6, [4, 8], json!([local]));
        let symbols = json!([
            symbol("TABLE", 14, [1, 3], json!([])),
            symbol("K", 5, [4, 9], json!([method])),
        ]);
        let scopes = [1, 2, 4, 6, 9, 10].map(|line| scope(&symbols, line));
        assert_eq!(scopes, ["", "TABLE", "K › run", "K › run", "K", ""]);
        assert_eq!(scope(&Value::Null, 1), "");
    }

    #[test]
    fn test_server_that_is_missing_or_stops() {
        let root = tempfile::TempDir::new().unwrap();
        let error = |command| {
            let server = Server {
                command,
                args: &[],
                languages: &[],
                keywords: "",
            };
            let (ask, questions) = channel();
            ask.send((1, question(Lookup::Definition, root.path())))
                .unwrap();
            let (sender, answers) = channel();
            serve(&server, root.path(), &[], &questions, &sender);
            answers.recv().unwrap().1.unwrap_err()
        };
        assert_eq!(error("no-such-server"), "no-such-server is not installed");
        let message = error("true");
        assert!(message.starts_with("true stopped"), "{message}");

        // The user asked something else before it had started
        let server = Server {
            command: "true",
            args: &[],
            languages: &[],
            keywords: "",
        };
        let ask = || question(Lookup::Definition, root.path());
        let (questions, waiting) = channel();
        questions.send((1, ask())).unwrap();
        questions.send((2, ask())).unwrap();
        let (sender, answers) = channel();
        serve(&server, root.path(), &[], &waiting, &sender);
        assert_eq!(answers.recv().unwrap().0, 2);
    }
}
