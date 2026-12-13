//! Pure decoding of `heiko-tools` call results and arguments: artifact
//! status and summaries, `read` line views, diffs, command output lines,
//! `find` paths, `grep` lines and literal highlight needles, and
//! `artifact_read` byte ranges.

use heiko_ui_data::diff;
use heiko_ui_plugin::{CallData, step};
use serde_json::Value;

use super::listing;
use crate::artifact_grant::{ArtifactGrant, ArtifactMetadata};

/// Metadata or an explicit absence reason from a finished tool result.
#[derive(Debug, PartialEq, Eq)]
pub enum ArtifactStatus {
    Available {
        metadata: ArtifactMetadata,
        source: String,
        source_complete: Option<bool>,
    },
    Unavailable(String),
}

pub fn artifact_status(data: &CallData) -> Option<ArtifactStatus> {
    let details = match data.result.as_ref()?.details.as_ref() {
        Some(details) => details,
        None => {
            return Some(ArtifactStatus::Unavailable(
                "metadata unavailable".into(),
            ));
        }
    };
    if let Some(artifact) =
        details.get("artifact").filter(|value| !value.is_null())
    {
        let Ok(metadata) = serde_json::from_value(artifact.clone()) else {
            return Some(ArtifactStatus::Unavailable(
                "invalid artifact metadata".into(),
            ));
        };
        return Some(ArtifactStatus::Available {
            metadata,
            source: artifact
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned(),
            source_complete: details
                .get("source_complete")
                .and_then(Value::as_bool),
        });
    }
    let reason = details
        .get("artifact_error")
        .and_then(Value::as_str)
        .or_else(|| {
            (details.get("total_bytes").and_then(Value::as_u64) == Some(0))
                .then_some("empty output")
        })
        .unwrap_or("metadata unavailable");
    Some(ArtifactStatus::Unavailable(reason.to_owned()))
}

/// Why a finished call's artifact was not kept, when the tool said so.
/// Provenance is the inspector's; a card mentions the artifact only
/// when keeping it failed.
pub(crate) fn artifact_error(data: &CallData) -> Option<ArtifactStatus> {
    data.result
        .as_ref()
        .and_then(|result| result.details.as_ref())
        .and_then(|details| details.get("artifact_error"))
        .and_then(Value::as_str)
        .map(|error| ArtifactStatus::Unavailable(error.to_owned()))
}

/// Compact title and quiet metadata for one artifact in the narrow inspector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ArtifactSummary {
    pub(crate) title: String,
    pub(crate) meta: String,
}

fn short_prefix(text: &str, max_chars: usize) -> &str {
    match text.char_indices().nth(max_chars) {
        Some((idx, _)) => &text[..idx],
        None => text,
    }
}

fn strip_nix_store_hash(segment: &str) -> Option<&str> {
    let (hash, rest) = segment.split_once('-')?;
    (hash.len() == 32
        && hash.bytes().all(|b| b.is_ascii_alphanumeric())
        && !rest.is_empty())
    .then_some(rest)
}

fn extract_http_context(source: &str) -> Option<String> {
    let (method, url) = if let Some(rest) = source.strip_prefix("http ") {
        let (method, url) = rest.split_once(' ')?;
        (Some(method.trim()), url.trim())
    } else if source.starts_with("http://") || source.starts_with("https://") {
        (None, source)
    } else {
        return None;
    };
    let host = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url)
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim();
    match (method.filter(|m| !m.is_empty()), host.is_empty()) {
        (Some(m), false) => Some(format!("{m} {host}")),
        (Some(m), true) => Some(m.to_owned()),
        (None, false) => Some(host.to_owned()),
        (None, true) => None,
    }
}

fn parse_source_path(source: &str) -> Option<(String, Option<String>)> {
    if source.is_empty()
        || source.starts_with("http ")
        || source.starts_with("http://")
        || source.starts_with("https://")
    {
        return None;
    }
    let looks_like_path = source.contains('/')
        || source.contains('\\')
        || (!source.chars().any(char::is_whitespace)
            && source.rsplit_once('.').is_some_and(|(stem, ext)| {
                !stem.is_empty() && !ext.is_empty()
            }));
    if !looks_like_path {
        return None;
    }
    let segments: Vec<&str> = source
        .split(['/', '\\'])
        .filter(|seg| !seg.is_empty() && *seg != ".")
        .collect();
    if segments.is_empty() {
        return None;
    }
    if segments.len() >= 3 && segments[0] == "nix" && segments[1] == "store" {
        return if segments.len() == 3 {
            let name = strip_nix_store_hash(segments[2]).unwrap_or(segments[2]);
            Some((name.to_owned(), None))
        } else {
            let basename = *segments.last()?;
            let parent = (segments.len() >= 5)
                .then(|| segments[segments.len() - 2])
                .filter(|dir| {
                    !dir.is_empty() && *dir != ".." && dir.chars().count() <= 24
                })
                .map(str::to_owned);
            Some((basename.to_owned(), parent))
        };
    }
    let basename = *segments.last()?;
    let parent = (segments.len() >= 2)
        .then(|| segments[segments.len() - 2])
        .filter(|dir| {
            !matches!(
                *dir,
                "" | "."
                    | ".."
                    | "home"
                    | "Users"
                    | "tmp"
                    | "var"
                    | "root"
                    | "private"
            ) && dir.chars().count() <= 24
        })
        .map(str::to_owned);
    Some((basename.to_owned(), parent))
}

pub(crate) fn artifact_summary(grant: &ArtifactGrant) -> ArtifactSummary {
    let short_id = short_prefix(&grant.artifact.id, 8);
    let short_digest = short_prefix(&grant.artifact.digest, 8);
    let source = grant.source.trim();
    let (title, context) = match parse_source_path(source) {
        Some((basename, parent)) => (basename, parent),
        None => {
            let title = format!("Artifact {short_id}");
            let context = extract_http_context(source).or_else(|| {
                (!source.is_empty()
                    && source != "unknown"
                    && source.chars().count() <= 24)
                    .then(|| source.to_owned())
            });
            (title, context)
        }
    };
    let mut parts = vec![listing::size(grant.artifact.size_bytes)];
    if !short_digest.is_empty() {
        parts.push(short_digest.to_owned());
    }
    if let Some(ctx) = context {
        parts.push(ctx);
    }
    if grant.source_complete == Some(false) {
        parts.push("incomplete".into());
    }
    ArtifactSummary {
        title,
        meta: parts.join(" · "),
    }
}

/// What a `read` gave the model: its lines, numbered from `first`, of a
/// file `total` lines long.
#[derive(Debug, PartialEq, Eq)]
pub struct ReadView {
    pub first: usize,
    pub total: usize,
    pub lines: Vec<String>,
}

impl ReadView {
    /// A finished text read's; none for a failed call or an image. A
    /// result without the counts reads as the whole file.
    pub fn of(data: &CallData) -> Option<Self> {
        let result = data.result.as_ref().filter(|result| !result.error)?;
        let details = result.details.as_ref();
        let count = |key| {
            details
                .and_then(|details| details.get(key))
                .and_then(Value::as_u64)
                .map(|n| n as usize)
        };
        if details
            .and_then(|details| details.get("kind"))
            .and_then(Value::as_str)
            .is_some_and(|kind| kind != "text")
        {
            return None;
        }
        // The notice the model got after them is not the file's.
        let lines: Vec<String> = result
            .text
            .lines()
            .take(count("returned_lines").unwrap_or(usize::MAX))
            .map(|line| line.replace('\t', "    "))
            .collect();
        Some(Self {
            first: count("offset").unwrap_or(1).max(1),
            total: count("total_lines").unwrap_or(lines.len()),
            lines,
        })
    }

    /// The line's receipt (ADR 0060): `29 lines` for the whole file,
    /// `60 of 612 lines` for a part of it.
    pub fn label(&self) -> String {
        let shown = self.lines.len();
        if self.first == 1 && shown >= self.total {
            return step::counted(self.total, "line");
        }
        format!(
            "{} of {}",
            heiko_ui_data::format::grouped(shown),
            step::counted(self.total, "line")
        )
    }
}

/// The diff a call's result carries, when it carries one.
pub fn diff_of(data: &CallData) -> Option<Vec<diff::DiffLine>> {
    let result = data.result.as_ref().filter(|result| !result.error)?;
    let text = result.details.as_ref()?.get("diff")?.as_str()?;
    Some(diff::parse(text))
}

/// What an `exec_command` or `write_stdin` call printed, line by line: the text the model got
/// once it ended, else its output so far.
pub fn output_lines(data: &CallData) -> Vec<String> {
    let text = match &data.result {
        Some(result) => result.text.as_str(),
        None => data.partial.as_deref().unwrap_or_default(),
    };
    text.lines().map(str::to_owned).collect()
}

/// The paths a `find` gave the model, without the notice after them.
pub fn found(data: &CallData) -> Option<Vec<String>> {
    let result = data.result.as_ref().filter(|result| !result.error)?;
    if result.text == "No files found matching pattern" {
        return Some(Vec::new());
    }
    let paths = result
        .text
        .split_once("\n\n[")
        .map_or(result.text.as_str(), |(paths, _)| paths);
    Some(paths.lines().map(str::to_owned).collect())
}

/// One line a `grep` gave the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrepLine {
    pub path: String,
    pub number: usize,
    pub text: String,
    /// It matched; else it is context around a match.
    pub matched: bool,
}

/// The lines a `grep` gave the model, read back from its text:
/// `path:12: text` for a match, `path-13- text` for context.
pub fn grep_lines(data: &CallData) -> Option<Vec<GrepLine>> {
    let result = data.result.as_ref().filter(|result| !result.error)?;
    if result.text == "No matches found" {
        return Some(Vec::new());
    }
    let lines = result
        .text
        .split_once("\n\n[")
        .map_or(result.text.as_str(), |(lines, _)| lines);
    Some(lines.lines().filter_map(grep_line).collect())
}

/// `path:12: text` or `path-13- text`, taken apart at the first
/// separator, number, the same separator and a space: the host always
/// writes that space, so a path like `foo-1-bar.rs` keeps its own
/// dashes and digits. Only a path that itself holds `-N- ` or `:N: `
/// reads back wrong.
fn grep_line(line: &str) -> Option<GrepLine> {
    line.char_indices().find_map(|(at, sep)| {
        let matched = match sep {
            ':' => true,
            '-' => false,
            _ => return None,
        };
        let rest = &line[at + 1..];
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        let text = rest[digits..].strip_prefix(sep)?.strip_prefix(' ')?;
        Some(GrepLine {
            path: line[..at].to_owned(),
            number: rest[..digits].parse().ok()?,
            text: text.to_owned(),
            matched,
        })
    })
}

/// What a `grep` looked for, when its matches can be found again
/// without a regex engine: a literal, or literals with `|` between
/// them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Needles {
    literals: Vec<String>,
    ignore_case: bool,
}

impl Needles {
    /// The characters that make a pattern more than its own text.
    const META: &str = r"\.^$*+?()[]{}";

    /// From a `grep` call's arguments. None when the pattern is a regex
    /// that says more than literals and `|`.
    pub fn of(args: &Value) -> Option<Self> {
        let pattern = args.get("pattern")?.as_str()?;
        let flag =
            |key: &str| args.get(key).and_then(Value::as_bool).unwrap_or(false);
        let literals: Vec<String> = if flag("literal") {
            vec![pattern.to_owned()]
        } else {
            pattern.split('|').map(str::to_owned).collect()
        };
        let plain =
            flag("literal") || !pattern.chars().any(|c| Self::META.contains(c));
        (plain && literals.iter().all(|literal| !literal.is_empty())).then(
            || Self {
                literals,
                ignore_case: flag("ignoreCase"),
            },
        )
    }

    /// Where `text` holds one of the literals: the first and last byte
    /// of each place, counted from 1, as [`heiko_ui_plugin::tree::Node::Marked`] takes them.
    /// Without regard to case, only ASCII letters fold.
    pub fn spans(&self, text: &str) -> Vec<(u32, u32)> {
        let bytes = text.as_bytes();
        let found = |at: usize| {
            self.literals.iter().map(String::as_bytes).find(|literal| {
                bytes[at..].get(..literal.len()).is_some_and(|window| {
                    if self.ignore_case {
                        window.eq_ignore_ascii_case(literal)
                    } else {
                        window == *literal
                    }
                })
            })
        };
        let mut spans = Vec::new();
        let mut at = 0;
        while at < bytes.len() {
            match found(at) {
                Some(literal) => {
                    spans.push((at as u32 + 1, (at + literal.len()) as u32));
                    at += literal.len();
                }
                None => at += 1,
            }
        }
        spans
    }
}

/// What an `artifact_read` read: the artifact, and the bytes from
/// `start` up to `end`, from its result's text.
pub fn artifact_range(data: &CallData) -> Option<(String, u64, u64)> {
    let result = data.result.as_ref().filter(|result| !result.error)?;
    let rest = result.text.strip_prefix("Read artifact ")?;
    let (id, range) = rest.split_once(" at bytes ")?;
    let (start, end) = range.trim().split_once("..")?;
    Some((id.to_owned(), start.parse().ok()?, end.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use heiko_ui_plugin::CallResult;
    use serde_json::json;

    use super::*;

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

    /// A grep line as the host writes it: `path:12: text` for a match,
    /// `path-13- text` for context.
    fn rendered(line: &GrepLine) -> String {
        let sep = if line.matched { ':' } else { '-' };
        format!("{}{sep}{}{sep} {}", line.path, line.number, line.text)
    }

    /// Whatever lines the host wrote, under paths made of digits, dashes,
    /// dots, slashes and colons, and with or without its notice after
    /// them, read back as those lines.
    #[hegel::test(test_cases = 500)]
    fn a_grep_reads_back_the_lines_the_host_wrote(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let lines: Vec<GrepLine> = tc
            .draw(
                gs::vecs(gs::tuples!(
                    gs::text().min_size(1).max_size(12).alphabet("ab19-./:_"),
                    gs::integers::<usize>().min_value(1).max_value(100_000),
                    gs::text().max_size(12).alphabet("x1 -:[]\t"),
                    gs::booleans(),
                ))
                .min_size(1)
                .max_size(6),
            )
            .into_iter()
            .map(|(path, number, text, matched)| GrepLine {
                path,
                number,
                text,
                matched,
            })
            .collect();
        let mut text =
            lines.iter().map(rendered).collect::<Vec<_>>().join("\n");
        if tc.draw(gs::booleans()) {
            text.push_str(
                "\n\n[100 matches limit reached. Use limit=200 for more, or refine pattern]",
            );
        }
        assert_eq!(grep_lines(&ended(&text, None, false)), Some(lines));
    }

    /// A path with a dash, a number and a dash in it is still the path:
    /// the line's own separators are the ones before its space.
    #[test]
    fn a_path_with_dashed_digits_is_not_a_context_line() {
        let data = ended("foo-1-bar.rs:3: x\nsrc/a.rs:7: ", None, false);
        assert_eq!(
            grep_lines(&data),
            Some(vec![
                GrepLine {
                    path: "foo-1-bar.rs".into(),
                    number: 3,
                    text: "x".into(),
                    matched: true,
                },
                GrepLine {
                    path: "src/a.rs".into(),
                    number: 7,
                    text: String::new(),
                    matched: true,
                },
            ])
        );
    }

    /// Whether `path` holds a separator, a number, the same separator
    /// and a space: then a line under it reads two ways.
    fn reads_two_ways(path: &str) -> bool {
        [':', '-'].into_iter().any(|sep| {
            path.match_indices(sep).any(|(at, _)| {
                let rest = &path[at + 1..];
                let digits =
                    rest.chars().take_while(char::is_ascii_digit).count();
                digits > 0
                    && rest[digits..].starts_with(sep)
                    && rest[digits + 1..].starts_with(' ')
            })
        })
    }

    /// A line as grep writes it (heiko-tools-host's `push_line`):
    /// `{path}{sep}{number}{sep} {text}`, `:` for a match, `-` for
    /// context, reads back as what was written, for any path that does
    /// not itself read two ways. Generator: paths and text built from
    /// pieces that look like separators and numbers, dates among them,
    /// so a separator in the path comes before the line's own.
    #[hegel::test]
    fn a_grep_line_reads_back_as_grep_wrote_it(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let pieces = || {
            gs::vecs(gs::sampled_from(vec![
                "notes", "-", ":", "2024", "01", "3", ".md", "/", " ", "x",
            ]))
        };
        let path: Vec<&str> = tc.draw(pieces().min_size(1).max_size(8));
        let path = path.concat();
        tc.assume(!reads_two_ways(&path));
        let text: Vec<&str> = tc.draw(pieces().max_size(8));
        let text = text.concat();
        let number: usize = tc.draw(gs::integers().min_value(1));
        let matched: bool = tc.draw(gs::booleans());
        let sep = if matched { ':' } else { '-' };
        assert_eq!(
            grep_line(&format!("{path}{sep}{number}{sep} {text}")),
            Some(GrepLine {
                path,
                number,
                text,
                matched,
            })
        );
    }

    /// Shrunk from `a_grep_line_reads_back_as_grep_wrote_it`: a number
    /// between dashes in a path is not a line number, nor is a date.
    #[test]
    fn a_date_in_a_path_is_not_a_line_number() {
        assert_eq!(
            grep_line("-2024-1- "),
            Some(GrepLine {
                path: "-2024".into(),
                number: 1,
                text: String::new(),
                matched: false,
            })
        );
        assert_eq!(
            grep_line("notes-2024-01-01.md:3: x"),
            Some(GrepLine {
                path: "notes-2024-01-01.md".into(),
                number: 3,
                text: "x".into(),
                matched: true,
            })
        );
    }

    /// Literal grep highlights match the regex engine: the spans
    /// [`Needles`] finds are where a regex of the escaped literals, `|`
    /// between them, finds its matches, leftmost first. Generator:
    /// literals and text from pieces that overlap, repeat and differ in
    /// case, so that two literals start at one place, one is inside
    /// another and a match runs into the next. Folding case, the text is
    /// ASCII: Needles folds only ASCII letters, as its doc says.
    #[hegel::test(test_cases = 500)]
    fn literal_grep_highlights_match_the_regex_engine(tc: hegel::TestCase) {
        use hegel::generators::{self as gs, Generator as _};
        let ignore_case: bool = tc.draw(gs::booleans());
        let literal: bool = tc.draw(gs::booleans());
        let mut pieces = vec!["a", "A", "b", "ab", "ba", "aa", " "];
        if !ignore_case {
            pieces.extend(["é", "É", "→"]);
        }
        let word = |pieces: Vec<&'static str>| {
            gs::vecs(gs::sampled_from(pieces))
                .min_size(1)
                .max_size(3)
                .map(|parts| parts.concat())
        };
        let literals: Vec<String> = if literal {
            let mut odd = pieces.clone();
            odd.extend([".", "|", "(", "*", "\\"]);
            vec![tc.draw(word(odd))]
        } else {
            tc.draw(gs::vecs(word(pieces.clone())).min_size(1).max_size(4))
        };
        let parts: Vec<&str> =
            tc.draw(gs::vecs(gs::sampled_from(pieces)).max_size(12));
        let text = parts.concat();

        let pattern = literals.join("|");
        let needles = Needles::of(&json!({
            "pattern": pattern,
            "literal": literal,
            "ignoreCase": ignore_case,
        }))
        .expect("literals");
        let escaped: Vec<String> =
            literals.iter().map(|l| regex::escape(l)).collect();
        let regex = regex::RegexBuilder::new(&escaped.join("|"))
            .case_insensitive(ignore_case)
            .build()
            .expect("escaped literals");
        let expected: Vec<(u32, u32)> = regex
            .find_iter(&text)
            .map(|found| (found.start() as u32 + 1, found.end() as u32))
            .collect();
        assert_eq!(needles.spans(&text), expected, "{literals:?} in {text:?}");
    }

    #[test]
    fn artifact_summary_handles_paths_nix_http_and_fallbacks() {
        let make = |source: &str, size_bytes: u64, complete: Option<bool>| {
            artifact_summary(&ArtifactGrant {
                artifact: ArtifactMetadata {
                    id: "01a2542d-f06a-722b-8c75-476700ee3488".into(),
                    digest: "f4dabae800000000000000000000000000000000000000000000000000000000".into(),
                    size_bytes,
                },
                owner_run_id: "run-1".into(),
                source: source.into(),
                source_complete: complete,
            })
        };

        assert_eq!(
            make(
                "/nix/store/4k9v2m3x8p1q7r5w6n0j2b4c8d9f1g3h-explorer-prompt.md",
                1514,
                Some(true)
            ),
            ArtifactSummary {
                title: "explorer-prompt.md".into(),
                meta: "1.5 KB · f4dabae8".into(),
            }
        );
        assert_eq!(
            make(
                "/nix/store/4k9v2m3x8p1q7r5w6n0j2b4c8d9f1g3h-heiko-skills/prompts/explorer-prompt.md",
                1514,
                Some(true)
            ),
            ArtifactSummary {
                title: "explorer-prompt.md".into(),
                meta: "1.5 KB · f4dabae8 · prompts".into(),
            }
        );
        assert_eq!(
            make("crates/heiko-ui-rune/src/screens.rs", 94_200, Some(true)),
            ArtifactSummary {
                title: "screens.rs".into(),
                meta: "92 KB · f4dabae8 · src".into(),
            }
        );
        assert_eq!(
            make("bash output", 1234, Some(false)),
            ArtifactSummary {
                title: "Artifact 01a2542d".into(),
                meta: "1.2 KB · f4dabae8 · bash output · incomplete".into(),
            }
        );
        assert_eq!(
            make("unknown", 512, None),
            ArtifactSummary {
                title: "Artifact 01a2542d".into(),
                meta: "512 B · f4dabae8".into(),
            }
        );
        assert_eq!(
            make(
                "http GET https://api.github.com/repos/org/repo/issues",
                4096,
                Some(true)
            ),
            ArtifactSummary {
                title: "Artifact 01a2542d".into(),
                meta: "4.0 KB · f4dabae8 · GET api.github.com".into(),
            }
        );
    }

    #[hegel::test(test_cases = 200)]
    fn artifact_summary_never_leaks_full_hash_uuid_or_nix_store_prefix(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;
        let full_id = "01a2542d-f06a-722b-8c75-476700ee3488";
        let full_digest =
            "f4dabae81234567890abcdef1234567890abcdef1234567890abcdef12345678";
        let nix_hash = "4k9v2m3x8p1q7r5w6n0j2b4c8d9f1g3h";
        let source = tc.draw(gs::sampled_from(vec![
            format!("/nix/store/{nix_hash}-pkg/explorer-prompt.md"),
            format!("/nix/store/{nix_hash}-explorer-prompt.md"),
            format!("/nix/store/{nix_hash}-pkg/sub/file.txt"),
            "/home/user/repo/src/lib.rs".into(),
            "Cargo.toml".into(),
            "bash output".into(),
            "unknown".into(),
            String::new(),
            "http GET https://example.com/a/b/c".into(),
        ]));
        let size_bytes = tc.draw(gs::integers::<u64>().max_value(50_000_000));
        let complete =
            tc.draw(gs::sampled_from(vec![None, Some(true), Some(false)]));
        let grant = ArtifactGrant {
            artifact: ArtifactMetadata {
                id: full_id.into(),
                digest: full_digest.into(),
                size_bytes,
            },
            owner_run_id: "run-1".into(),
            source,
            source_complete: complete,
        };
        let summary = artifact_summary(&grant);
        let combined = format!("{}\n{}", summary.title, summary.meta);
        assert!(!summary.title.is_empty());
        assert!(!combined.contains(full_id));
        assert!(!combined.contains(full_digest));
        assert!(!combined.contains("/nix/store/"));
        assert!(!combined.contains(nix_hash));
        assert!(!combined.contains("observed source"));
    }
}
