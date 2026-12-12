//! Keeps the editor on the editable source while Luau analyzes a private workspace.

use std::{
    collections::BTreeMap,
    error::Error,
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc::{self, Sender},
    thread,
};

use serde_json::{Value, json};
use url::Url;

use super::{Import, Project, Role, replacement, write};

const MAX_MESSAGE: usize = 16 * 1024 * 1024;
type Result<T> = std::result::Result<T, Box<dyn Error>>;

enum Incoming {
    Editor(io::Result<Option<Value>>),
    Server(io::Result<Option<Value>>),
}

/// Runs one local project against a Luau language server installed for development.
pub fn run(root: &Path) -> Result<()> {
    let project = Project::read(root)?;
    let temporary = tempfile::tempdir()?;
    let stage = temporary.path().canonicalize()?;
    project.stage(&stage)?;
    let mut proxy = Proxy::new(project, stage)?;
    let executable =
        std::env::var_os("HEIKO_LUAU_LSP").unwrap_or_else(|| "luau-lsp".into());
    let mut child = Command::new(&executable)
        .args(["lsp", "--flag", "LuauSolverV2=true"])
        .current_dir(&proxy.stage)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|error| {
            io::Error::other(format!("cannot start {executable:?}: {error}"))
        })?;
    let mut input = child.stdin.take().expect("child stdin");
    let output = child.stdout.take().expect("child stdout");
    let (messages, receive) = mpsc::channel();
    let editor = messages.clone();
    thread::spawn(move || {
        pump(BufReader::new(io::stdin().lock()), editor, Incoming::Editor)
    });
    thread::spawn(move || {
        pump(BufReader::new(output), messages, Incoming::Server)
    });

    let result = (|| -> Result<()> {
        let mut stdout = io::stdout().lock();
        while let Ok(incoming) = receive.recv() {
            match incoming {
                Incoming::Editor(message) => {
                    let Some(mut message) = message? else { break };
                    match proxy.editor(&mut message)? {
                        Forward::Server => write_message(&mut input, &message)?,
                        Forward::Editor => {
                            write_message(&mut stdout, &message)?
                        }
                        Forward::Ignore => {}
                    }
                    if message["method"] == "exit" {
                        break;
                    }
                }
                Incoming::Server(message) => {
                    let Some(mut message) = message? else {
                        return Err(io::Error::other(
                            "Luau language server exited",
                        )
                        .into());
                    };
                    if message["method"] == "workspace/configuration"
                        && let Some(id) = message.get("id")
                        && let Some(items) =
                            message["params"]["items"].as_array()
                    {
                        let settings = json!({
                            "platform": {"type": "standard"},
                            "sourcemap": {"enabled": false},
                        });
                        let result = vec![settings; items.len()];
                        write_message(
                            &mut input,
                            &json!({
                                "jsonrpc": "2.0", "id": id, "result": result,
                            }),
                        )?;
                        continue;
                    }
                    if proxy.server(&mut message)? {
                        write_message(&mut stdout, &message)?;
                    }
                }
            }
        }
        Ok(())
    })();
    drop(input);
    if child.try_wait()?.is_none() {
        let _ = child.kill();
    }
    let _ = child.wait();
    result
}

fn pump(
    mut reader: impl BufRead,
    send: Sender<Incoming>,
    origin: impl Fn(io::Result<Option<Value>>) -> Incoming,
) {
    loop {
        let message = read_message(&mut reader);
        let more = matches!(message, Ok(Some(_)));
        if send.send(origin(message)).is_err() || !more {
            break;
        }
    }
}

pub fn read_message(reader: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut content = None;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 {
            return if content.is_none() {
                Ok(None)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "incomplete LSP headers",
                ))
            };
        }
        if header.trim().is_empty() {
            break;
        }
        if let Some((key, value)) = header.split_once(':')
            && key.eq_ignore_ascii_case("Content-Length")
        {
            content = value
                .trim()
                .parse::<usize>()
                .ok()
                .filter(|length| *length <= MAX_MESSAGE);
        }
    }
    let mut bytes = vec![
        0;
        content.ok_or_else(|| io::Error::other(
            "invalid LSP content length"
        ))?
    ];
    reader.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(io::Error::other)
}

pub fn write_message(
    writer: &mut impl Write,
    message: &Value,
) -> io::Result<()> {
    let bytes = serde_json::to_vec(message)?;
    write!(writer, "Content-Length: {}\r\n\r\n", bytes.len())?;
    writer.write_all(&bytes)?;
    writer.flush()
}

#[derive(Clone, Copy)]
enum Forward {
    Server,
    Editor,
    Ignore,
}

struct Proxy {
    project: Project,
    stage: PathBuf,
    root_uri: Url,
    stage_uri: Url,
    documents: BTreeMap<String, Document>,
    pending: BTreeMap<String, Request>,
}

struct Request {
    path: String,
    version: Option<i64>,
}

impl Proxy {
    fn new(project: Project, stage: PathBuf) -> Result<Self> {
        let root_uri = directory_uri(&project.map.root)?;
        let stage_uri = directory_uri(&stage)?;
        let documents = project
            .map
            .sources
            .iter()
            .map(|(path, source)| {
                (
                    path.clone(),
                    Document::new(
                        path,
                        source.text.clone(),
                        &source.imports,
                        None,
                    ),
                )
            })
            .collect();
        Ok(Self {
            project,
            stage,
            root_uri,
            stage_uri,
            documents,
            pending: BTreeMap::new(),
        })
    }

    fn editor(&mut self, message: &mut Value) -> Result<Forward> {
        let method = message["method"].as_str().unwrap_or_default().to_owned();
        if method == "initialize" {
            let params = &mut message["params"];
            params["rootUri"] = json!(self.stage_uri.as_str());
            params["rootPath"] = json!(self.stage);
            params["workspaceFolders"] = json!([{ "uri": self.stage_uri.as_str(), "name": self.project.map.package }]);
            params["capabilities"]["workspace"]["configuration"] = json!(true);
            params["capabilities"]["general"]["positionEncodings"] =
                json!(["utf-16"]);
            return Ok(Forward::Server);
        }
        let Some(uri) = message
            .pointer("/params/textDocument/uri")
            .and_then(Value::as_str)
        else {
            replace_uris(message, &self.root_uri, &self.stage_uri, &|_| true);
            return Ok(Forward::Server);
        };
        let Some(path) = relative(uri, &self.project.map.root)
            .filter(|path| self.documents.contains_key(path))
            .filter(|path| {
                self.project.map.sources[path].role != Role::Contract
            })
        else {
            if let Some(id) = message.get("id") {
                *message =
                    json!({ "jsonrpc": "2.0", "id": id, "result": null });
                return Ok(Forward::Editor);
            }
            return Ok(Forward::Ignore);
        };
        let params = &mut message["params"];
        let version = params
            .pointer("/textDocument/version")
            .and_then(Value::as_i64);
        match method.as_str() {
            "textDocument/didOpen" => {
                let original = params
                    .pointer("/textDocument/text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        io::Error::other("didOpen lacks source text")
                    })?;
                self.edit(&path, original.to_owned(), version)?;
                params["textDocument"]["text"] =
                    json!(self.documents[&path].staged);
            }
            "textDocument/didChange" => {
                let mut original = self.documents[&path].original.clone();
                let changes =
                    params["contentChanges"].as_array().ok_or_else(|| {
                        io::Error::other("didChange lacks contentChanges")
                    })?;
                for change in changes {
                    let text = change["text"].as_str().ok_or_else(|| {
                        io::Error::other("didChange lacks text")
                    })?;
                    if let Some(range) = change.get("range") {
                        let start = offset(&original, &range["start"])?;
                        let end = offset(&original, &range["end"])?;
                        if start > end {
                            return Err(io::Error::other(
                                "didChange range is reversed",
                            )
                            .into());
                        }
                        original.replace_range(start..end, text);
                    } else {
                        original = text.to_owned();
                    }
                }
                self.edit(&path, original, version)?;
                params["contentChanges"] =
                    json!([{ "text": self.documents[&path].staged }]);
            }
            "textDocument/didClose" => {
                let saved =
                    std::fs::read_to_string(self.project.map.root.join(&path))
                        .unwrap_or_else(|_| {
                            self.project.map.sources[&path].text.clone()
                        });
                self.edit(&path, saved, None)?;
            }
            _ => {
                self.documents[&path].positions(params, true);
                if let Some(id) = message.get("id") {
                    self.pending.insert(
                        id.to_string(),
                        Request {
                            path: path.clone(),
                            version: self.documents[&path].version,
                        },
                    );
                }
            }
        }
        replace_uris(message, &self.root_uri, &self.stage_uri, &|_| true);
        Ok(Forward::Server)
    }

    fn edit(
        &mut self,
        path: &str,
        source: String,
        version: Option<i64>,
    ) -> Result<()> {
        let imports = self.project.edit_imports(path, &source);
        let document = Document::new(path, source, &imports, version);
        write(&self.stage.join(path), document.staged.as_bytes())?;
        self.documents.insert(path.to_owned(), document);
        Ok(())
    }

    fn server(&mut self, message: &mut Value) -> Result<bool> {
        if let Some(result) = message.get_mut("result") {
            if let Some(capabilities) = result
                .get_mut("capabilities")
                .and_then(Value::as_object_mut)
            {
                capabilities.retain(|name, _| {
                    matches!(
                        name.as_str(),
                        "textDocumentSync"
                            | "completionProvider"
                            | "hoverProvider"
                            | "definitionProvider"
                            | "diagnosticProvider"
                            | "positionEncoding"
                    )
                });
                capabilities.insert("positionEncoding".into(), json!("utf-16"));
                if let Some(completion) =
                    capabilities.get_mut("completionProvider")
                {
                    completion["resolveProvider"] = json!(false);
                }
            }
        }
        let mut path = None;
        if message.get("method").is_none()
            && let Some(id) = message.get("id")
            && let Some(request) = self.pending.remove(&id.to_string())
        {
            if self.documents[&request.path].version != request.version {
                *message = json!({ "jsonrpc": "2.0", "id": id, "error": {
                    "code": -32801, "message": "document changed"
                }});
                return Ok(true);
            }
            path = Some(request.path);
        }
        if message["method"] == "textDocument/publishDiagnostics" {
            let params = &message["params"];
            let Some(document) = params["uri"]
                .as_str()
                .and_then(|uri| relative(uri, &self.stage))
                .and_then(|path| self.documents.get(&path))
            else {
                return Ok(false);
            };
            if params["version"]
                .as_i64()
                .is_some_and(|version| Some(version) != document.version)
            {
                return Ok(false);
            }
        }
        self.response_positions(message, path.as_deref())?;
        replace_uris(message, &self.stage_uri, &self.root_uri, &|uri| {
            relative(uri, &self.stage)
                .is_some_and(|path| self.documents.contains_key(&path))
        });
        Ok(true)
    }

    fn response_positions(
        &self,
        value: &mut Value,
        parent: Option<&str>,
    ) -> Result<()> {
        if let Some(items) = value.as_array_mut() {
            for item in items {
                self.response_positions(item, parent)?;
            }
        } else if let Some(fields) = value.as_object_mut() {
            let uri_key = ["uri", "targetUri"]
                .into_iter()
                .find(|key| fields.contains_key(*key));
            let target = uri_key
                .and_then(|key| fields[key].as_str())
                .and_then(|uri| relative(uri, &self.stage));
            if let (Some(key), Some(target)) = (uri_key, target.as_deref()) {
                let range = fields
                    .get("targetSelectionRange")
                    .or_else(|| fields.get("range"));
                if let Some(range) = range
                    && let Some(location) =
                        self.contract_location(target, range)?
                {
                    fields.insert(key.into(), location["uri"].clone());
                    for range in
                        ["range", "targetRange", "targetSelectionRange"]
                    {
                        if fields.contains_key(range) {
                            fields.insert(
                                range.into(),
                                location["range"].clone(),
                            );
                        }
                    }
                    if let Some(origin) = fields.get_mut("originSelectionRange")
                        && let Some(document) =
                            parent.and_then(|path| self.documents.get(path))
                    {
                        document.positions(origin, false);
                    }
                    return Ok(());
                }
            }
            let context = target.as_deref().or(parent);
            if fields.contains_key("line") && fields.contains_key("character") {
                if let Some(document) =
                    context.and_then(|path| self.documents.get(path))
                {
                    document.position(value, false);
                }
            } else {
                for (name, field) in fields {
                    let context = if name == "originSelectionRange" {
                        parent
                    } else {
                        context
                    };
                    self.response_positions(field, context)?;
                }
            }
        }
        Ok(())
    }

    fn contract_location(
        &self,
        target: &str,
        selected: &Value,
    ) -> Result<Option<Value>> {
        if target != Role::Client.sdk().expect("client SDK") {
            return Ok(None);
        }
        let Some(line) = selected["start"]["line"].as_u64() else {
            return Ok(None);
        };
        let Some((_, name)) = self
            .project
            .modules
            .client
            .lines()
            .nth(line as usize)
            .and_then(|line| line.split_once(" -- services."))
        else {
            return Ok(None);
        };
        let Some(location) = self
            .project
            .map
            .definitions
            .get(&format!("services.{name}"))
        else {
            return Ok(None);
        };
        let source = &self.documents[&location.file].original;
        let uri = file_uri(&self.project.map.root.join(&location.file))?;
        Ok(Some(json!({ "uri": uri.as_str(), "range": {
            "start": position(source, location.start_byte),
            "end": position(source, location.end_byte),
        }})))
    }
}

struct Document {
    original: String,
    staged: String,
    edits: Vec<[usize; 4]>,
    version: Option<i64>,
}

impl Document {
    fn new(
        path: &str,
        original: String,
        imports: &[Import],
        version: Option<i64>,
    ) -> Self {
        let mut staged = String::new();
        let mut edits = Vec::new();
        let mut previous = 0;
        for site in imports {
            let [start, end] = site.literal;
            staged.push_str(&original[previous..start]);
            let staged_start = staged.len();
            staged.push_str(&replacement(path, site));
            edits.push([start, end, staged_start, staged.len()]);
            previous = end;
        }
        staged.push_str(&original[previous..]);
        Self {
            original,
            staged,
            edits,
            version,
        }
    }

    fn positions(&self, value: &mut Value, forward: bool) {
        if let Some(items) = value.as_array_mut() {
            for item in items {
                self.positions(item, forward);
            }
        } else if let Some(fields) = value.as_object_mut() {
            if fields.contains_key("line") && fields.contains_key("character") {
                self.position(value, forward);
            } else {
                for field in fields.values_mut() {
                    self.positions(field, forward);
                }
            }
        }
    }

    fn position(&self, value: &mut Value, forward: bool) {
        let (before, after) = if forward {
            (&self.original, &self.staged)
        } else {
            (&self.staged, &self.original)
        };
        let Ok(at) = offset(before, value) else {
            return;
        };
        let mut shift = 0isize;
        for &[start, end, mapped_start, mapped_end] in &self.edits {
            let (start, end, mapped_start, mapped_end) = if forward {
                (start, end, mapped_start, mapped_end)
            } else {
                (mapped_start, mapped_end, start, end)
            };
            if at < start {
                break;
            }
            if at < end {
                *value = position(after, mapped_start);
                return;
            }
            shift = mapped_end as isize - end as isize;
        }
        *value = position(after, at.saturating_add_signed(shift));
    }
}

fn offset(source: &str, at: &Value) -> io::Result<usize> {
    let invalid = || io::Error::other("invalid UTF-16 document position");
    let line = at["line"].as_u64().ok_or_else(invalid)? as usize;
    let column = at["character"].as_u64().ok_or_else(invalid)? as usize;
    let mut lines = source.split_inclusive('\n');
    let mut line_start = 0;
    for _ in 0..line {
        line_start += lines.next().ok_or_else(invalid)?.len();
    }
    let mut skipped = 0;
    let text = lines
        .next()
        .unwrap_or_default()
        .trim_end_matches(['\n', '\r']);
    for (byte, character) in text.char_indices() {
        if skipped == column {
            return Ok(line_start + byte);
        }
        skipped += character.len_utf16();
    }
    if skipped == column {
        Ok(line_start + text.len())
    } else {
        Err(invalid())
    }
}

fn position(source: &str, offset: usize) -> Value {
    let prefix = &source[..offset];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count();
    let last_line = prefix.rsplit('\n').next().unwrap_or_default();
    json!({ "line": line, "character": last_line.encode_utf16().count() })
}

fn relative(uri: &str, root: &Path) -> Option<String> {
    let path = Url::parse(uri).ok()?.to_file_path().ok()?;
    path.strip_prefix(root).ok()?.to_str().map(str::to_owned)
}

fn directory_uri(path: &Path) -> io::Result<Url> {
    Url::from_directory_path(path)
        .map_err(|_| io::Error::other("invalid workspace path"))
}

fn file_uri(path: &Path) -> io::Result<Url> {
    Url::from_file_path(path)
        .map_err(|_| io::Error::other("invalid source path"))
}

fn replace_uris(
    value: &mut Value,
    from: &Url,
    to: &Url,
    include: &impl Fn(&str) -> bool,
) {
    match value {
        Value::String(text)
            if text.trim_end_matches('/')
                == from.as_str().trim_end_matches('/') =>
        {
            *text = to.as_str().trim_end_matches('/').to_owned();
        }
        Value::String(text)
            if text.starts_with(from.as_str()) && include(text) =>
        {
            text.replace_range(..from.as_str().len(), to.as_str());
        }
        Value::Object(fields) => {
            for (key, value) in fields {
                if !matches!(key.as_str(), "text" | "newText") {
                    replace_uris(value, from, to, include);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                replace_uris(item, from, to, include);
            }
        }
        _ => {}
    }
}
