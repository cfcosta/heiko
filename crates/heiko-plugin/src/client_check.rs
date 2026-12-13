//! Strict authoring diagnostics before anything loads an opted-in package.

use std::{path::Path, process::Command};

use heiko_luau_plugins_host::{
    client_fixture,
    client_import_graph::import_sites,
    runtime::Files,
};
use heiko_ui_client::{
    bundle::{Pin, Verified},
    type_names::type_symbol,
};
use heiko_ui_client_luau::{
    Cancellation,
    bundle::{Approval, load_contributions},
};
use serde::Serialize;

use crate::{
    client_editor::{Definition, Error, Project, Role},
    client_types,
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Location {
    pub file: String,
    pub line: usize,
    pub column: usize,
    pub end_column: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Diagnostic {
    pub code: &'static str,
    pub package: String,
    pub role: Role,
    pub span: Location,
    pub message: &'static str,
    pub expected_type: String,
    pub suggestion: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub related: Option<Definition>,
}

impl std::fmt::Display for Diagnostic {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            out,
            "{} {:?} {}:{}:{} [{}] {}. Expected {}. {}",
            self.package,
            self.role,
            self.span.file,
            self.span.line,
            self.span.column,
            self.code,
            self.message,
            self.expected_type,
            self.suggestion
        )?;
        if let Some(related) = &self.related {
            write!(
                out,
                " ({}:{}:{})",
                related.file, related.line, related.column
            )?;
        }
        Ok(())
    }
}

pub fn check(folder: &Path, files: &Files) -> Vec<Diagnostic> {
    match Project::from_files(folder, files) {
        Ok(project) => analyze(&project),
        Err(error) => vec![project_failure(files, error)],
    }
}

/// Runs the installer’s bounded descriptor preparation using the author’s
/// captured sources and public schema lock.
pub fn layout_descriptor(folder: &Path, files: &Files) -> Option<Diagnostic> {
    let client = files.manifest.client.as_ref()?;
    let error = client_fixture::Package::preview(files, folder)
        .and_then(|package| package.validate_descriptors())
        .err()?;
    Some(descriptor_error(
        &files.manifest.name,
        &client.entry,
        &error,
    ))
}

/// Checks descriptors from the exact verified bytes a standalone pack will emit.
pub fn archive_descriptor(archive: &Verified) -> Option<Diagnostic> {
    let metadata = archive.metadata();
    let pins = archive
        .pins()
        .iter()
        .filter_map(|(alias, pin)| match pin {
            Pin::Available(pin) => Some((alias.clone(), pin.as_ref().clone())),
            Pin::OptionalUnavailable(_) => None,
        })
        .collect();
    let approval = Approval {
        package: &metadata.package,
        digest: archive.digest(),
        pins: &pins,
    };
    let descriptor = || {
        let collection =
            load_contributions(archive, &approval, &Cancellation::default())
                .map_err(|error| error.safe_summary())?;
        if collection.contributions().is_empty() {
            return Err("the entry declares no public contributions".to_owned());
        }
        Ok(())
    };
    descriptor().err().map(|error| {
        descriptor_error(metadata.package.as_str(), &metadata.entry, &error)
    })
}

fn descriptor_error(package: &str, entry: &str, error: &str) -> Diagnostic {
    diagnostic(
        package,
        Role::Client,
        Location::start(entry),
        "client_descriptor",
        "The client entry did not declare a valid layout",
        "a public contribution or a non-empty ui.contributions collection",
        &format!(
            "Check the entry's contribution constructors and IDs ({error})"
        ),
    )
}

fn project_failure(files: &Files, error: Error) -> Diagnostic {
    let package = &files.manifest.name;
    let client = files.manifest.client.as_ref().expect("opted-in package");
    let mut diagnostic = diagnostic(
        package,
        Role::Client,
        Location::start(&client.entry),
        "client_source_roles",
        "Could not resolve client sources",
        "a declared client entry",
        "Review the client and provider entries in heiko.toml",
    );
    match error {
        Error::Contract(error) => {
            diagnostic.code = "client_contract";
            diagnostic.role = Role::Contract;
            diagnostic.span = Location {
                file: error.span.file,
                line: error.span.line,
                column: error.span.column,
                end_column: error.span.column + 1,
            };
            diagnostic.message = "The service contract is invalid";
            diagnostic.expected_type =
                "a literal contract matching the public service schema"
                    .to_owned();
            diagnostic.suggestion = "Use literal fields and check the declared version, scope, rows, and operations".to_owned();
        }
        Error::Imports { file, message } => {
            diagnostic.code = "client_import";
            diagnostic.message = "A literal module import cannot be resolved";
            diagnostic.expected_type =
                "an allowed source-role dependency".to_owned();
            diagnostic.suggestion = "Check that the local module exists and is reachable from this entry".to_owned();
            if let Some((role, span)) =
                import_location(files, file.as_deref(), &message)
            {
                diagnostic.role = role;
                diagnostic.span = span;
            }
        }
        Error::Pins(_) => {
            diagnostic.code = "client_import_pin";
            diagnostic.span = Location::start("heiko.toml");
            diagnostic.message =
                "A client import has no matching public schema";
            diagnostic.expected_type = "the exact service, version, and operations declared in client.imports".to_owned();
            diagnostic.suggestion = format!(
                "Check the import declaration and {}. Run heiko-plugin pin-client . --provider <provider-folder>",
                crate::client_editor::PIN_FILE
            );
        }
        Error::Package(_) | Error::Io { .. } => {}
    }
    diagnostic
}

fn analyze(project: &Project) -> Vec<Diagnostic> {
    if let Some((file, role, line)) = project.weakened_mode() {
        return vec![diagnostic(
            &project.map.package,
            role,
            Location {
                line,
                ..Location::start(file)
            },
            "client_strict_mode",
            "This source disables strict checking",
            "strict Luau",
            "Remove the mode directive or use --!strict",
        )];
    }
    let setup_failure = || {
        environment_failure(
            project,
            "client_analyzer_workspace",
            "Could not stage the analyzer workspace",
            "Check that the temporary directory can be written",
        )
    };
    let Ok(workspace) = tempfile::tempdir() else {
        return vec![setup_failure()];
    };
    let Ok(files) = project.stage(workspace.path()) else {
        return vec![setup_failure()];
    };
    let program = std::env::var_os("HEIKO_LUAU_ANALYZE")
        .unwrap_or_else(|| "luau-analyze".into());
    let Ok(output) = Command::new(program)
        .args(["--mode=strict", "--formatter=plain"])
        .args(files)
        .current_dir(workspace.path())
        .output()
    else {
        return vec![environment_failure(
            project,
            "client_analyzer_unavailable",
            "Could not start the required Luau analyzer",
            "Install luau-analyze or set HEIKO_LUAU_ANALYZE to the analyzer binary",
        )];
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut diagnostics = Vec::new();
    for stream in [&stdout, &stderr] {
        let mut lines = stream.lines().peekable();
        while let Some(line) = lines.next() {
            let mut message = line.to_owned();
            while let Some(detail) =
                lines.next_if(|line| line.starts_with('\t'))
            {
                message.push(' ');
                message.push_str(detail.trim());
            }
            diagnostics.extend(analyzer_error(
                project,
                workspace.path(),
                &message,
            ));
        }
    }
    diagnostics.sort_by(|a, b| {
        (&a.span, a.code, &a.suggestion).cmp(&(&b.span, b.code, &b.suggestion))
    });
    diagnostics.dedup_by(|a, b| {
        a.span == b.span && a.code == b.code && a.suggestion == b.suggestion
    });
    let reported_error = stdout.lines().chain(stderr.lines()).any(|line| {
        line.contains(") TypeError:") || line.contains(") SyntaxError:")
    });
    if diagnostics.is_empty() && (!output.status.success() || reported_error) {
        diagnostics.push(environment_failure(
            project,
            "client_analyzer_failed",
            "The Luau analyzer could not finish strict checking",
            "Check that the analyzer matches the development environment",
        ));
    }
    diagnostics
}

fn analyzer_error(
    project: &Project,
    staged: &Path,
    text: &str,
) -> Option<Diagnostic> {
    let (position, message) = text.split_once(": (W")?;
    let (_, message) = message.split_once(") ")?;
    let (category, details) = message.split_once(": ")?;
    let syntax = category == "SyntaxError";
    if !syntax && category != "TypeError" {
        return None;
    }
    let (file_and_line, columns) = position.rsplit_once(':')?;
    let (file, line) = file_and_line.rsplit_once(':')?;
    let file = Path::new(file);
    let file = file
        .strip_prefix(staged)
        .or_else(|_| file.strip_prefix("."))
        .unwrap_or(file);
    let file = file.to_str()?;
    let source = project.map.sources.get(file)?;
    let line = line.parse::<usize>().ok()?;
    let (start, end) = columns.split_once('-').unwrap_or((columns, columns));
    let column = project.original_column(file, line, start.parse().ok()?);
    let end_column = project.original_column(file, line, end.parse().ok()?);
    let mut error = diagnostic(
        &project.map.package,
        source.role,
        Location {
            file: file.to_owned(),
            line,
            column,
            end_column,
        },
        if syntax {
            "client_syntax"
        } else {
            "client_type_error"
        },
        if syntax {
            "Luau syntax is invalid"
        } else {
            "A value does not match the source role's SDK"
        },
        if syntax {
            "valid Luau syntax"
        } else {
            "a value from the declared SDK type"
        },
        if syntax {
            "Check the syntax at this location"
        } else {
            "Use the SDK member or type declared for this source role"
        },
    );
    if !syntax {
        specialize(project, details, &mut error);
    }
    Some(error)
}

fn specialize(project: &Project, details: &str, error: &mut Diagnostic) {
    if details.contains("ExactRowEditorInputs")
        || (details.contains("ClientComponent<")
            && details.contains("missing field 'input_fields'"))
    {
        error.message =
            "The row editor input_fields must match the helper's inputs";
        error.expected_type =
            "a projection of each named component input".into();
        error.suggestion =
            "Map each component input to a public field of the page query"
                .into();
        return;
    }
    if details.contains("ClientComponent<")
        && details.contains("missing field 'update'")
    {
        error.message = "The row editor component requires an update callback";
        error.expected_type =
            "a ClientComponent with init, view and update".into();
        error.suggestion =
            "Import the component from its client helper module".into();
        return;
    }
    if details.starts_with("Key '")
        && details.ends_with("' not found in table 'Services'")
    {
        error.code = "client_undeclared_service";
        error.message = "The client service requires a pin";
        error.expected_type = "an alias from client.imports".into();
        error.suggestion =
            "Declare the service alias and pin its public contract".into();
        return;
    }
    if let Some((misspelling, table)) = details
        .strip_prefix("Key '")
        .and_then(|part| part.split_once("' not found in table '"))
        .and_then(|(name, table)| Some((name, table.strip_suffix('\'')?)))
        && misspelling.len() <= 128
        && misspelling.is_ascii()
        && let Some((name, definition)) =
            nearest_member(project, table, misspelling)
    {
        error.code = "client_unknown_member";
        error.message = "This member is absent from the imported SDK";
        error.expected_type = if table == "UI" {
            "a declared SDK member"
        } else {
            "a declared service field or operation"
        }
        .to_owned();
        error.suggestion = format!("Use {name}");
        error.related = definition.cloned();
        return;
    }
    if error.role == Role::Provider
        && let Some((command, location)) = project
            .map
            .definitions
            .iter()
            .filter(|(name, _)| {
                name.split('.').count() == 3 && name.contains(".commands.")
            })
            .find(|(name, _)| {
                name.rsplit_once('.')
                    .is_some_and(|(_, command)| details.contains(command))
            })
    {
        error.code = "client_handler_mismatch";
        error.message = "The handler does not match its service declaration";
        error.expected_type =
            "a row handler returning a patch with the declared field types"
                .to_owned();
        error.suggestion = format!("Match the handler to {command}");
        error.related = Some(location.clone());
        return;
    }
    if details.contains("ExactClientArguments")
        && let Some((_, argument)) =
            details.split_once("unknown client command argument ")
    {
        error.message = "The command call contains an unknown argument";
        error.expected_type =
            "only fields declared by the pinned service command".into();
        error.suggestion =
            format!("Remove the undeclared field {argument:?} from the call");
        return;
    }
    if let Some(primitive) = details
        .strip_prefix("Expected this to be '")
        .and_then(|suffix| suffix.split_once('\'').map(|(value, _)| value))
        .filter(|value| {
            matches!(*value, "string" | "number" | "boolean" | "nil")
        })
    {
        error.expected_type = primitive.to_owned();
    }
}

fn nearest_member<'a>(
    project: &'a Project,
    table: &str,
    misspelling: &str,
) -> Option<(String, Option<&'a Definition>)> {
    if table == "UI" {
        let name = nearest_name(client_types::ui_members(), misspelling)?;
        return Some((format!("ui.{name}"), None));
    }
    let (alias, pin, groups) =
        project.pins.iter().find_map(|(alias, pin)| {
            if table == type_symbol("client-service", alias) {
                Some((alias, pin, &["queries", "commands"][..]))
            } else if table == type_symbol("client-row", alias) {
                Some((alias, pin, &["row"][..]))
            } else {
                None
            }
        })?;
    let members = groups.iter().flat_map(|group| match *group {
        "queries" => pin.queries.keys().collect::<Vec<_>>(),
        "commands" => pin.commands.keys().collect(),
        _ => pin.row.keys().collect(),
    });
    let member = nearest_name(members.map(String::as_str), misspelling)?;
    let related = groups.iter().find_map(|group| {
        project
            .map
            .definitions
            .get(&format!("services.{alias}.{group}.{member}"))
    });
    Some((format!("{alias}.{member}"), related))
}

fn nearest_name<'a>(
    names: impl Iterator<Item = &'a str>,
    misspelling: &str,
) -> Option<&'a str> {
    let mut candidates = names
        .filter_map(|name| {
            let edits = distance(name, misspelling);
            (edits <= 2).then_some((edits, name))
        })
        .collect::<Vec<_>>();
    candidates.sort_unstable();
    candidates.dedup();
    let (best, name) = *candidates.first()?;
    if candidates.get(1).is_some_and(|(edits, _)| *edits == best) {
        return None;
    }
    Some(name)
}

fn distance(left: &str, right: &str) -> usize {
    let mut row = (0..=right.len()).collect::<Vec<_>>();
    for (i, left) in left.bytes().enumerate() {
        let mut previous = row[0];
        row[0] = i + 1;
        for (j, right) in right.bytes().enumerate() {
            let value = (previous + usize::from(left != right))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            previous = std::mem::replace(&mut row[j + 1], value);
        }
    }
    row[right.len()]
}

fn import_location(
    files: &Files,
    file: Option<&str>,
    message: &str,
) -> Option<(Role, Location)> {
    let path_chain = message.split(':').next()?;
    let mut path_chain = path_chain.split(" -> ");
    let entry = file.unwrap_or(path_chain.next()?);
    let role = if entry.starts_with("tests/") {
        Role::Test
    } else if entry == files.entry() {
        Role::Provider
    } else {
        Role::Client
    };
    let has_target = message.contains("cannot import another entry")
        || message.contains("unresolved module");
    let mut path = entry;
    let mut target = None;
    if file.is_none() {
        for next in path_chain {
            if let Some(previous) = target.replace(next) {
                path = previous;
            }
        }
        if !has_target {
            path = target.take().unwrap_or(path);
        }
    }
    if !(path.starts_with("src/") || path.starts_with("tests/"))
        || !path.ends_with(".luau")
    {
        return None;
    }
    let mut location = Location::start(path);
    if let Some((_, after)) = message.split_once("line ")
        && let Some(line) =
            after.split(':').next().and_then(|line| line.parse().ok())
    {
        location.line = line;
    }
    if let Some(module) =
        target.and_then(|path| path.strip_prefix("src/")?.strip_suffix(".luau"))
    {
        let source = if path == files.entry() {
            Some(files.source.as_str())
        } else if files
            .manifest
            .client
            .as_ref()
            .is_some_and(|client| path == client.entry)
        {
            files.client.as_ref().map(|client| client.source.as_str())
        } else {
            path.strip_prefix("src/")
                .and_then(|path| path.strip_suffix(".luau"))
                .and_then(|name| files.libs.get(name).map(String::as_str))
        };
        if let Some(source) = source
            && let Ok(sites) = import_sites(source)
            && let Some(site) =
                sites.into_iter().find(|site| site.name == module)
        {
            let before = &source[..site.source.start];
            location.line =
                before.bytes().filter(|byte| *byte == b'\n').count() + 1;
            location.column =
                before.rsplit('\n').next().map_or(1, |line| line.len() + 1);
            location.end_column = location.column + site.source.len();
        }
    }
    Some((role, location))
}

impl Location {
    fn start(file: &str) -> Self {
        Self {
            file: file.to_owned(),
            line: 1,
            column: 1,
            end_column: 1,
        }
    }
}

#[allow(clippy::too_many_arguments, reason = "one structured diagnostic")]
fn diagnostic(
    package: &str,
    role: Role,
    span: Location,
    code: &'static str,
    message: &'static str,
    expected: &str,
    suggestion: &str,
) -> Diagnostic {
    Diagnostic {
        code,
        package: package.to_owned(),
        role,
        span,
        message,
        expected_type: expected.to_owned(),
        suggestion: suggestion.to_owned(),
        related: None,
    }
}

fn environment_failure(
    project: &Project,
    code: &'static str,
    message: &'static str,
    suggestion: &str,
) -> Diagnostic {
    let file = project
        .map
        .sources
        .iter()
        .find(|(_, source)| source.role == Role::Client)
        .map_or("heiko.toml", |(path, _)| path.as_str());
    diagnostic(
        &project.map.package,
        Role::Client,
        Location::start(file),
        code,
        message,
        "a working strict Luau analyzer",
        suggestion,
    )
}
