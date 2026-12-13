//! heiko-tools' UI (ADR 0017): the cards of its tools in a run's
//! transcript, each a view tree (ADR 0045). `exec_command` and
//! `write_stdin` show the lines the model got of their output, and how
//! the command ended in their foot; `read`, the lines the model
//! got; `edit` and `write`, the diff they made; `ls`, the directory;
//! `find`, the paths; `grep`, the matching lines under their files, what
//! it looked for marked in them;
//! `artifact_read`, how much of the artifact it read.
//!
//! The host builds the plugin's tools on the run's workspace, where they
//! act (`heiko-tools-host`); this UI draws what they return.

pub mod decode;
pub mod listing;
pub(crate) mod listing_card;
pub(crate) mod output_card;
pub mod term;

use std::collections::BTreeMap;

use heiko_ui_data::{diff, syntax};
use heiko_ui_plugin::{
    CallData,
    Fold,
    Handle,
    Manifest,
    RunCx,
    UiPlugin,
    ViewCx,
    points::{self, AtCard, AtRun},
    step::{self, Body, Match, Receipt, Step},
    tree::{
        ButtonSize,
        Kind,
        Node,
        Tone::{Bad, Good},
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use self::decode::{
    ArtifactStatus,
    GrepLine,
    Needles,
    ReadView,
    artifact_range,
    artifact_status,
    diff_of,
    found,
    grep_lines,
    output_lines,
};
use self::{
    decode::{artifact_error, artifact_summary},
    listing::DirListing,
};
use crate::artifact_grant::{ArtifactGrant, ArtifactRecord};

/// The name heiko-tools goes by in the interface.
pub const NAME: &str = "heiko-tools";

/// heiko-tools with its UI.
#[derive(Debug, Clone, Copy, Default)]
pub struct ToolsUi;

/// What the UI state keys of the artifacts' last previews start with,
/// before each one's id: the range the host half read, or why not.
pub(crate) const PREVIEW: &str = "preview/";

/// Serializable grant fold shared by live and reloaded runs, including phones.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct State {
    pub grants: BTreeMap<String, ArtifactGrant>,
    pub error: Option<String>,
}

impl Fold for State {
    type Record = ArtifactRecord;

    fn apply(&mut self, record: ArtifactRecord, _run: &mut dyn RunCx) {
        let ArtifactRecord::ArtifactGrant(grant) = record;
        let id = grant.artifact.id.clone();
        if self
            .grants
            .get(&id)
            .is_some_and(|previous| previous != &grant)
        {
            self.error = Some("Conflicting artifact grants".into());
        } else {
            self.grants.insert(id, grant);
        }
    }
}

/// What a card asks the host half: a range of an artifact the run was
/// granted, to preview it.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Read {
        run: heiko_agent::tool::RunId,
        id: String,
        offset: u64,
        encoding: String,
    },
}

/// What the host half answers an [`Action::Read`]: the range read, or
/// why it could not be.
#[derive(Debug, Serialize, Deserialize)]
pub struct ActionReply {
    pub id: String,
    pub range: Option<Value>,
    pub error: Option<String>,
}

/// Quiet error line when an artifact could not be kept or read.
fn artifact_error_node(reason: &str) -> Node {
    Node::Toned {
        text: format!("Artifact unavailable: {reason}"),
        tone: Bad,
        mono: true,
    }
}

/// How a command ended, as the stamp its card ends with: `exit 0`,
/// `exit 100`. None while it runs, which its row's mark says, and for a
/// call that failed before the command ran.
pub(crate) fn outcome(data: &CallData) -> Option<Receipt> {
    let stamp = |label: String, tone| Receipt::stamp(label, tone);
    let result = data.result.as_ref()?;
    let term = result
        .details
        .as_ref()
        .and_then(|details| details.get("term"));
    let status = term
        .and_then(|term| term.get("status"))
        .and_then(Value::as_str);
    if status == Some("running")
        || (status.is_none() && result.text.contains("is still running: "))
    {
        return None;
    }
    let code = term
        .and_then(|term| term.get("exitCode"))
        .and_then(Value::as_i64)
        .or_else(|| {
            result.text.lines().rev().find_map(|line| {
                line.strip_prefix("Command exited with code ")?
                    .trim()
                    .parse()
                    .ok()
            })
        });
    match code {
        Some(0) => Some(stamp("exit 0".into(), Good)),
        Some(code) => Some(stamp(format!("exit {code}"), Bad)),
        None if result.error => None,
        None => Some(stamp("exit 0".into(), Good)),
    }
}

/// What a command's receipt says beside its stamp: the process a call
/// left running, to write to; for `write_stdin`, how many lines came
/// back.
pub(crate) fn command_label(tool: &str, data: &CallData) -> Option<Receipt> {
    let result = data.result.as_ref()?;
    if tool == "write_stdin" {
        let output = result
            .text
            .split_once("\n\n[process")
            .map_or(result.text.as_str(), |(output, _)| output);
        let lines = match output {
            "(no new output)" | "(no output)" => 0,
            output => output.lines().count(),
        };
        return Some(Receipt::count(lines, "new line"));
    }
    let term = result.details.as_ref()?.get("term")?;
    (term.get("status").and_then(Value::as_str) == Some("running"))
        .then(|| term.get("process").and_then(Value::as_u64))
        .flatten()
        .map(|process| Receipt::measure(format!("process {process}")))
}

/// `5 matches · 2 files`.
pub(crate) fn grep_label(lines: &[GrepLine]) -> Vec<Receipt> {
    let matches = lines.iter().filter(|line| line.matched).count();
    if matches == 0 {
        return vec![Receipt::measure("no matches")];
    }
    let mut files: Vec<&str> =
        lines.iter().map(|line| line.path.as_str()).collect();
    files.sort_unstable();
    files.dedup();
    vec![
        Receipt::count(matches, "match"),
        Receipt::count(files.len(), "file"),
    ]
}

/// A `grep`'s body: the lines it found, what `needles` find in a
/// matching line marked.
pub(crate) fn grep_matches(
    lines: &[GrepLine],
    needles: Option<&Needles>,
) -> Body {
    Body::Matches {
        lines: lines
            .iter()
            .map(|line| {
                let text = line.text.replace('\t', "    ");
                Match {
                    spans: match needles {
                        Some(needles) if line.matched => needles.spans(&text),
                        _ => Vec::new(),
                    },
                    path: line.path.clone(),
                    number: line.number,
                    text,
                    matched: line.matched,
                }
            })
            .collect(),
    }
}

/// An `artifact_read`'s receipt: `4.0 KB of 18 KB`, or how much was read
/// when the run's grants do not tell the artifact's `size`.
pub(crate) fn artifact_receipt(
    start: u64,
    end: u64,
    size: Option<u64>,
) -> Receipt {
    let read = listing::size(end.saturating_sub(start));
    match size.filter(|size| *size > 0) {
        Some(size) => {
            Receipt::measure(format!("{read} of {}", listing::size(size)))
        }
        None => Receipt::measure(read),
    }
}

/// The tree's name for a language heiko-ui-kit highlights.
fn lang_name(lang: syntax::Lang) -> &'static str {
    use syntax::Lang;
    match lang {
        Lang::Bash => "bash",
        Lang::Go => "go",
        Lang::JavaScript => "javascript",
        Lang::Json => "json",
        Lang::Luau => "luau",
        Lang::Markdown => "markdown",
        Lang::Nix => "nix",
        Lang::Python => "python",
        Lang::Rust => "rust",
        Lang::Toml => "toml",
        Lang::Tsx => "tsx",
        Lang::TypeScript => "typescript",
    }
}

/// The action of the inspector's preview buttons, whose arguments are
/// the [`Action`] to ask the host half.
const ACT: &str = "act";
impl UiPlugin for ToolsUi {
    type State = State;
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        NAME
    }

    fn reply(&self, reply: Value, handle: &Handle) {
        if let Ok(reply) = serde_json::from_value::<ActionReply>(reply) {
            let preview =
                reply.range.unwrap_or_else(|| json!({"error": reply.error}));
            handle.set_ui(format!("{PREVIEW}{}", reply.id), Some(preview));
        }
    }

    fn declaration(&self) -> heiko_ui_plugin::Declaration {
        heiko_ui_plugin::Declaration::new()
            .seams(&[heiko_ui_plugin::Seam::Tools])
            .services(&[
                heiko_ui_plugin::services::names::WORKSPACE_DIR,
                heiko_ui_plugin::services::names::RUN_REPOS,
                heiko_ui_plugin::services::names::RUN_WAKE,
                heiko_ui_plugin::services::names::RUN_COMMANDS,
                heiko_ui_plugin::services::names::AGENT_REPO,
            ])
            .provides(&[crate::artifact_grant::SERVICE])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().contribute(points::CARD, card).contribute(
            points::INSPECTOR,
            |_: &AtRun, view| {
                let state = view.state?;
                let run = view.run?.id.clone();
                let previews: BTreeMap<String, Value> = view
                    .ui_state()
                    .iter()
                    .filter_map(|(key, preview)| {
                        let id = key.strip_prefix(PREVIEW)?;
                        Some((id.to_owned(), preview.clone()))
                    })
                    .collect();
                Some(inspector(state, &run, &previews))
            },
        )
    }

    /// What its trees' buttons ask: the inspector's previews.
    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        if action == ACT
            && let Ok(act) = serde_json::from_value::<Action>(args.clone())
        {
            view.handle.act(act);
        }
    }
}

/// The inspector's artifacts: each one the run was granted, rendered as a
/// compact card with its title, quiet size/hash metadata, optional preview,
/// and compact preview buttons.
pub(crate) fn inspector(
    state: &State,
    run: &heiko_agent::tool::RunId,
    previews: &BTreeMap<String, Value>,
) -> Node {
    let mut pieces = vec![Node::Heading {
        text: format!("Artifacts · {}", state.grants.len()),
    }];
    if let Some(error) = &state.error {
        pieces.push(artifact_error_node(error));
    }
    for grant in state.grants.values() {
        let id = grant.artifact.id.clone();
        let summary = artifact_summary(grant);
        let mut entry = vec![
            Node::Line {
                children: vec![Node::rich(format!("**{}**", summary.title))],
            },
            Node::num(summary.meta),
        ];
        let preview = previews.get(&id);
        let field = |key: &str| preview.and_then(|value| value.get(key));
        let next_offset = field("next_offset").and_then(Value::as_u64);
        let data = field("data").and_then(Value::as_str).unwrap_or("");
        if !data.is_empty() {
            let offset = field("offset").and_then(Value::as_u64).unwrap_or(0);
            if offset > 0 {
                entry.push(Node::num(format!(
                    "offset {}",
                    listing::size(offset)
                )));
            }
            entry.push(Node::Scroll {
                height: Some(8.0),
                children: vec![Node::Code {
                    lang: None,
                    text: data.to_owned(),
                    first_line: None,
                }],
            });
        }
        if let Some(error) = field("error").and_then(Value::as_str) {
            entry.push(artifact_error_node(error));
        }
        let button = |encoding: &str, label: &str| Node::Button {
            label: label.into(),
            action: ACT.into(),
            args: json!(Action::Read {
                run: run.clone(),
                id: id.clone(),
                offset: next_offset.unwrap_or(0),
                encoding: encoding.into(),
            }),
            kind: Kind::Plain,
            icon: None,
            size: ButtonSize::Small,
            wide: false,
        };
        entry.push(Node::row([
            button("utf8", "Preview"),
            button("base64", "Base64"),
        ]));
        pieces.push(Node::Card { children: entry });
    }
    Node::stack(pieces)
}

/// The subject of a call to one of its tools: the argument it is about.
fn subject(tool: &str, args: &Value) -> Option<String> {
    let text = |key: &str| args.get(key).and_then(Value::as_str);
    match tool {
        "exec_command" => text("cmd").map(str::to_owned),
        // `write_stdin` reads as the process and what it was typed.
        "write_stdin" => {
            let process = args.get("process_id").and_then(Value::as_i64)?;
            Some(match text("chars").filter(|chars| !chars.is_empty()) {
                Some(chars) => format!("#{process} ← {}", chars.escape_debug()),
                None => format!("#{process}"),
            })
        }
        // grep and find read best as `"pattern" path`.
        "grep" | "find" => match (text("pattern"), text("path")) {
            (Some(pattern), Some(path)) => {
                Some(format!("\"{pattern}\" {path}"))
            }
            (Some(pattern), None) => Some(format!("\"{pattern}\"")),
            (None, path) => path.map(str::to_owned),
        },
        "artifact_read" => text("id").map(str::to_owned),
        _ => text("path").map(str::to_owned),
    }
}

/// A `read`'s step: its lines as code, highlighted as its path's
/// language, and how many of how many it read.
fn read_step(data: &CallData, step: Step) -> Step {
    let Some(read) = ReadView::of(data) else {
        return step;
    };
    let lang = data
        .args
        .get("path")
        .and_then(Value::as_str)
        .and_then(syntax::Lang::of_path)
        .map(lang_name);
    let receipt = if read.first == 1 && read.lines.len() >= read.total {
        Receipt::count(read.total, "line")
    } else {
        Receipt::measure(read.label())
    };
    let lang = lang.map(str::to_owned);
    let first_line = Some(read.first.max(1) as u32);
    let text = (!read.lines.is_empty()).then(|| read.lines.join("\n"));
    // Provenance is the inspector's; the step says only that keeping it
    // failed.
    let body = match artifact_error(data) {
        Some(ArtifactStatus::Unavailable(reason)) => Some(Body::Tree {
            node: Box::new(Node::stack(
                text.map(|text| Node::Code {
                    lang,
                    text,
                    first_line,
                })
                .into_iter()
                .chain([artifact_error_node(&reason)]),
            )),
            folds: true,
            inset: false,
        }),
        _ => text.map(|text| Body::Code {
            lang,
            text,
            first_line,
        }),
    };
    Step {
        receipt: vec![receipt],
        body,
        ..step
    }
}

/// A call to one of its tools, as a step.
fn card(at: &AtCard, view: &mut ViewCx<'_, ToolsUi>) -> Option<Step> {
    let data = &at.data;
    let step = Step {
        subject: subject(&at.tool, &data.args),
        ..Step::default()
    };
    match at.tool.as_str() {
        "exec_command" | "write_stdin" => {
            let card = output_card::card(&at.tool, data, at.cut.is_some());
            Some(Step {
                receipt: card.receipt,
                failed: card.failed,
                body: card.body,
                going: card.going,
                ..step
            })
        }
        "read" => Some(read_step(data, step)),
        "edit" | "write" => {
            let Some(details) = data
                .result
                .as_ref()
                .filter(|result| !result.error)
                .and_then(|result| result.details.as_ref())
            else {
                return Some(step);
            };
            let Some(text) = details.get("diff").and_then(Value::as_str) else {
                return Some(step);
            };
            let (added, removed) = diff::counts(&diff::parse(text));
            let created =
                details.get("created").and_then(Value::as_bool) == Some(true);
            let path = data.args.get("path").and_then(Value::as_str);
            Some(Step {
                receipt: vec![Receipt::Diff {
                    added: added as u64,
                    removed: removed as u64,
                    new: created,
                }],
                body: Some(Body::Diff {
                    text: text.to_owned(),
                    path: path.map(str::to_owned),
                }),
                ..step
            })
        }
        listing::TOOL => {
            let Some(listing) = data
                .result
                .as_ref()
                .filter(|result| !result.error)
                .and_then(|result| result.details.as_ref())
                .and_then(DirListing::parse)
            else {
                return Some(step);
            };
            Some(Step {
                receipt: vec![Receipt::measure(listing.summary())],
                body: listing_card::body(&listing),
                ..step
            })
        }
        "find" => {
            let Some(paths) = found(data) else {
                return Some(step);
            };
            Some(Step {
                receipt: vec![if paths.is_empty() {
                    Receipt::measure("no files")
                } else {
                    Receipt::count(paths.len(), "file")
                }],
                body: (!paths.is_empty()).then(|| Body::Names {
                    names: paths.into_iter().map(step::Name::plain).collect(),
                    noun: "file".into(),
                }),
                ..step
            })
        }
        "grep" => {
            let Some(lines) = grep_lines(data) else {
                return Some(step);
            };
            let needles = Needles::of(&data.args);
            Some(Step {
                receipt: grep_label(&lines),
                body: (!lines.is_empty())
                    .then(|| grep_matches(&lines, needles.as_ref())),
                ..step
            })
        }
        "artifact_read" => {
            let Some((id, start, end)) = artifact_range(data) else {
                return Some(step);
            };
            let size = view
                .state
                .and_then(|state| state.grants.get(&id))
                .map(|grant| grant.artifact.size_bytes);
            Some(Step {
                receipt: vec![artifact_receipt(start, end, size)],
                ..step
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use heiko_ui_plugin::CallResult;

    use super::*;
    use crate::artifact_grant::ArtifactMetadata;

    fn ended(text: &str, details: Option<Value>, error: bool) -> CallData {
        CallData {
            result: Some(CallResult {
                text: text.into(),
                details,
                error,
            }),
            ..CallData::default()
        }
    }

    /// A command's stamp says how it ended, its exit code, good only at
    /// 0; while it runs, and when its call left it going, there is no
    /// stamp: its row's mark says it runs (ADR 0075).
    #[test]
    fn a_command_is_stamped_with_how_it_stands() {
        let stamp = |label: &str, tone| Some(Receipt::stamp(label, tone));
        let term = |status: &str, code: Option<i32>| {
            Some(json!({"term": {"status": status, "exitCode": code,
                "process": 3}}))
        };
        assert_eq!(outcome(&CallData::default()), None);
        let done = ended("ok", term("exited", Some(0)), false);
        assert_eq!(outcome(&done), stamp("exit 0", Good));
        let failed = ended("FAIL", term("exited", Some(100)), false);
        assert_eq!(outcome(&failed), stamp("exit 100", Bad));
        let going = ended("so far", term("running", None), false);
        assert_eq!(outcome(&going), None);
        assert_eq!(
            command_label("exec_command", &going),
            Some(Receipt::measure("process 3"))
        );
        assert_eq!(command_label("exec_command", &done), None);
        // Without a terminal, the text says it.
        let text = ended("x\n\nCommand exited with code 2", None, true);
        assert_eq!(outcome(&text), stamp("exit 2", Bad));
        assert_eq!(outcome(&ended("no such workdir", None, true)), None);
        assert_eq!(
            command_label("write_stdin", &ended("a\nb\nc", None, false)),
            Some(Receipt::count(3, "new line"))
        );
    }

    /// A `read` gives its lines as code from its first line, in its
    /// path's language, and counts them when it read the whole file.
    #[test]
    fn a_read_is_code_from_its_first_line() {
        let text: String = (1..=10).map(|n| format!("line {n}\n")).collect();
        let data = CallData {
            args: json!({ "path": "src/a.rs" }),
            ..ended(&text, Some(json!({ "total_lines": 10 })), false)
        };
        let step = read_step(&data, Step::default());
        assert_eq!(step.receipt, vec![Receipt::count(10, "line")]);
        let Some(Body::Code {
            lang,
            text,
            first_line,
        }) = step.body
        else {
            panic!("code");
        };
        assert_eq!((lang.as_deref(), first_line), (Some("rust"), Some(1)));
        assert_eq!(text.lines().count(), 10);
    }

    /// The label counts matches and files; no matches and a failed grep
    /// read back as nothing and as no lines.
    #[test]
    fn a_grep_label_counts_matches_and_files() {
        let line = |path: &str, matched| GrepLine {
            path: path.into(),
            number: 1,
            text: String::new(),
            matched,
        };
        let lines = [
            line("src/a.rs", true),
            line("src/a.rs", false),
            line("src/b.rs", true),
        ];
        let said = |lines: &[GrepLine]| {
            grep_label(lines)
                .iter()
                .map(Receipt::text)
                .collect::<Vec<_>>()
                .join(" · ")
        };
        assert_eq!(said(&lines), "2 matches · 2 files");
        assert_eq!(said(&lines[..1]), "1 match · 1 file");
        assert_eq!(
            grep_lines(&ended("No matches found", None, false)),
            Some(Vec::new())
        );
        assert_eq!(said(&[]), "no matches");
        assert_eq!(grep_lines(&ended("bad pattern", None, true)), None);
    }

    /// A grep for literals marks them in its matching lines, after each
    /// line's number; a pattern that says more marks nothing.
    #[test]
    fn a_grep_for_literals_marks_them() {
        let needles =
            Needles::of(&json!({ "pattern": "retry_after|RetryPolicy" }))
                .expect("literals");
        assert_eq!(
            needles.spans("policy: &RetryPolicy, retry_after"),
            [(10, 20), (23, 33)]
        );
        assert!(needles.spans("retrypolicy").is_empty());
        let folded = Needles::of(
            &json!({ "pattern": "retrypolicy", "ignoreCase": true }),
        )
        .expect("a literal");
        assert_eq!(folded.spans("é RetryPolicy"), [(4, 14)]);
        // As a literal, the pattern's characters are its own.
        let literal =
            Needles::of(&json!({ "pattern": "a.b(|", "literal": true }))
                .expect("a literal");
        assert_eq!(literal.spans("xa.b(|"), [(2, 6)]);
        for pattern in ["a.b", "fn \\w+", "(a|b)", "a|", "", "^use", "x*"] {
            assert_eq!(
                Needles::of(&json!({ "pattern": pattern })),
                None,
                "{pattern}"
            );
        }
        assert_eq!(Needles::of(&json!({})), None);

        let line = |number, text: &str, matched| GrepLine {
            path: "src/a.rs".into(),
            number,
            text: text.into(),
            matched,
        };
        let lines = [
            line(5, "pub struct RetryPolicy {", true),
            line(12, "    max: u32,", false),
        ];
        let Body::Matches { lines: found } =
            grep_matches(&lines, Some(&needles))
        else {
            panic!("matches");
        };
        assert_eq!(found[0].spans, vec![(12, 22)]);
        assert!(found[1].spans.is_empty() && !found[1].matched);
        // Without literals to find, the line is there unmarked.
        let Body::Matches { lines: found } = grep_matches(&lines, None) else {
            panic!("matches");
        };
        assert!(found[0].spans.is_empty());
    }

    /// An artifact read says how much it read of how much; with no size
    /// known, only how much was read.
    #[test]
    fn an_artifact_read_says_its_share() {
        assert_eq!(
            artifact_receipt(0, 4096, Some(18 * 1024)).text(),
            "4.0 KB of 18 KB"
        );
        assert_eq!(artifact_receipt(0, 10, None).text(), "10 B");
        assert_eq!(
            artifact_range(&ended(
                "Read artifact art-7c21 at bytes 0..4096",
                None,
                false
            )),
            Some(("art-7c21".into(), 0, 4096))
        );
    }

    fn collect_visible_text(node: &Node, out: &mut Vec<String>) {
        match node {
            Node::Text { text }
            | Node::Rich { text }
            | Node::Mono { text }
            | Node::Num { text }
            | Node::Say { text }
            | Node::Heading { text }
            | Node::Toned { text, .. } => out.push(text.clone()),
            Node::Button { label, .. } => out.push(label.clone()),
            Node::Stack { children }
            | Node::Row { children }
            | Node::Line { children }
            | Node::Card { children }
            | Node::Scroll { children, .. } => {
                for child in children {
                    collect_visible_text(child, out);
                }
            }
            Node::Code { text, .. } => out.push(text.clone()),
            _ => {}
        }
    }

    /// Inspector artifact cards show clean basenames/short labels and compact
    /// size + 8-char hash metadata without dumping raw `/nix/store/...` paths,
    /// 64-char SHA-256 hashes, full UUIDs, or `observed source complete` walls.
    #[test]
    fn inspector_artifacts_render_compact_cards_without_raw_walls() {
        let full_id = "01a2542d-f06a-722b-8c75-476700ee3488";
        let full_digest =
            "f4dabae81234567890abcdef1234567890abcdef1234567890abcdef12345678";
        let nix_path = "/nix/store/4k9v2m3x8p1q7r5w6n0j2b4c8d9f1g3h-heiko-skills/explorer-prompt.md";
        let mut state = State::default();
        state.grants.insert(
            full_id.into(),
            ArtifactGrant {
                artifact: ArtifactMetadata {
                    id: full_id.into(),
                    digest: full_digest.into(),
                    size_bytes: 1514,
                },
                owner_run_id: "run-1".into(),
                source: nix_path.into(),
                source_complete: Some(true),
            },
        );
        let run = heiko_agent::tool::RunId("run-1".into());
        let tree = inspector(&state, &run, &BTreeMap::new());
        let mut texts = Vec::new();
        collect_visible_text(&tree, &mut texts);
        let joined = texts.join("\n");

        assert!(joined.contains("Artifacts · 1"), "{joined}");
        assert!(joined.contains("**explorer-prompt.md**"), "{joined}");
        assert!(joined.contains("1.5 KB · f4dabae8"), "{joined}");
        assert!(joined.contains("Preview"), "{joined}");
        assert!(joined.contains("Base64"), "{joined}");
        assert!(!joined.contains(full_id), "full UUID leaked: {joined}");
        assert!(
            !joined.contains(full_digest),
            "64-char hash leaked: {joined}"
        );
        assert!(
            !joined.contains("/nix/store/"),
            "raw nix store path leaked: {joined}"
        );
        assert!(
            !joined.contains("observed source"),
            "internal status leaked: {joined}"
        );

        // The card itself is a Node::Card and preserves the full id in Action::Read args.
        let Node::Stack { children } = &tree else {
            panic!("expected stack");
        };
        let Node::Card { children: card } = &children[1] else {
            panic!("expected artifact entry in Node::Card");
        };
        let Node::Row { children: actions } = card.last().unwrap() else {
            panic!("expected action row");
        };
        assert_eq!(actions.len(), 2);
        let Node::Button { args, .. } = &actions[0] else {
            panic!("expected preview button");
        };
        assert_eq!(args["id"], full_id);
        assert_eq!(args["encoding"], "utf8");
    }
}
