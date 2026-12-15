//! Pure decoding of `heiko-tools` call results and arguments: artifact
//! status and summaries, `read` line views, diffs, command output lines,
//! `find` paths, `grep` lines and literal highlight needles, and
//! `artifact_read` byte ranges.

use heiko_ui_data::diff;
use heiko_ui_plugin::CallData;
pub use heiko_ui_plugin::wire_dto::tools::{
    ArtifactSummary,
    GrepLine,
    Needles,
    ReadView,
    artifact_range,
    found,
    grep_line,
    grep_lines,
    output_lines,
};
use serde_json::Value;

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

pub fn artifact_summary(grant: &ArtifactGrant) -> ArtifactSummary {
    heiko_ui_plugin::wire_dto::tools::artifact_summary(
        &grant.artifact.id,
        &grant.artifact.digest,
        grant.artifact.size_bytes,
        &grant.source,
        grant.source_complete,
    )
}

/// The diff a call's result carries, when it carries one.
pub fn diff_of(data: &CallData) -> Option<Vec<diff::DiffLine>> {
    let result = data.result.as_ref().filter(|result| !result.error)?;
    let text = result.details.as_ref()?.get("diff")?.as_str()?;
    Some(diff::parse(text))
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
