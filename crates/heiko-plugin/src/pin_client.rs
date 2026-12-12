use std::{
    collections::BTreeMap,
    io::{self, Write},
    path::{Path, PathBuf},
};

use heiko_luau_plugins_host::{
    client_bundle::public_exports,
    client_fixture::PIN_FILE,
    client_pins::{Pin, SchemaPins},
    packages,
};
use heiko_ui_client::resolve::{Resolutions, Unavailable, resolve};
use serde::Serialize;

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Selection<'a> {
    Available {
        provider: &'a str,
        service: &'a str,
        version: u32,
        queries: Vec<&'a str>,
        commands: Vec<&'a str>,
    },
    OptionalUnavailable {
        reason: Unavailable,
    },
}

impl<'a> From<&'a Pin> for Selection<'a> {
    fn from(pin: &'a Pin) -> Self {
        match pin {
            Pin::Available(pin) => Self::Available {
                provider: pin.provider.as_str(),
                service: &pin.name,
                version: pin.version.get(),
                queries: pin.queries.keys().map(String::as_str).collect(),
                commands: pin.commands.keys().map(String::as_str).collect(),
            },
            Pin::OptionalUnavailable(reason) => {
                Self::OptionalUnavailable { reason: *reason }
            }
        }
    }
}

impl std::fmt::Display for Selection<'_> {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Available {
                provider,
                service,
                version,
                queries,
                commands,
            } => {
                write!(out, "{service} v{version} from {provider}")?;
                if !queries.is_empty() {
                    write!(out, " with queries {}", queries.join(", "))?;
                }
                if !commands.is_empty() {
                    write!(out, " with commands {}", commands.join(", "))?;
                }
                Ok(())
            }
            Self::OptionalUnavailable { reason } => match reason {
                Unavailable::Missing => write!(out, "optional service missing"),
                Unavailable::Incompatible => {
                    write!(out, "optional service incompatible")
                }
            },
        }
    }
}

#[derive(Serialize)]
struct Change<'a> {
    alias: &'a str,
    before: Option<Selection<'a>>,
    after: Option<Selection<'a>>,
}

#[derive(Serialize)]
struct Report<'a> {
    package: &'a str,
    imports: BTreeMap<&'a str, Selection<'a>>,
    changes: Vec<Change<'a>>,
}

/// Explicitly selected folders are the drafting inventory. Their public
/// declarations are read as data and no package is activated.
pub fn run(
    folder: &Path,
    providers: &[PathBuf],
    update: bool,
    json: bool,
) -> Result<(), String> {
    let files = packages::read(folder)?;
    let client = files
        .manifest
        .client
        .as_ref()
        .ok_or("package has no client declaration")?;
    let path = folder.join(PIN_FILE);
    let (package, local) = public_exports(&files)?;
    let mut inventory = Vec::new();
    for path in providers {
        let (id, services) = public_exports(&packages::read(path)?)?;
        if services.is_empty() {
            return Err(format!("{} declares no public services", id.as_str()));
        }
        inventory.extend(services);
    }
    let mut resolved = resolve(
        &package,
        &local,
        &inventory,
        &BTreeMap::new(),
        client.imports.clone(),
        &Resolutions::new(),
    )
    .map_err(|error| error.to_string())?;
    resolved.retain(|alias, _| client.imports.contains_key(alias));
    let next = SchemaPins::from_resolutions(&resolved);
    next.save_reviewed(&path, &client.imports, |previous, changed| {
        if previous.is_some() && !update {
            return Err(format!(
                "{PIN_FILE} already exists. Use pin-client with --update."
            ));
        }
        let imports = next
            .imports()
            .iter()
            .map(|(alias, pin)| (alias.as_str(), pin.into()))
            .collect();
        let changes = changed
            .iter()
            .map(|alias| Change {
                alias,
                before: previous
                    .and_then(|pins| pins.imports().get(alias))
                    .map(Into::into),
                after: next.imports().get(alias).map(Into::into),
            })
            .collect();
        let report = Report {
            package: package.as_str(),
            imports,
            changes,
        };
        let mut stdout = io::stdout().lock();
        if json {
            serde_json::to_writer(&mut stdout, &report)
                .map_err(|error| error.to_string())?;
            writeln!(stdout).map_err(|error| error.to_string())?;
        } else {
            for (alias, selection) in &report.imports {
                writeln!(stdout, "{alias} resolves to {selection}")
                    .map_err(|error| error.to_string())?;
            }
            for change in &report.changes {
                let was = change
                    .before
                    .as_ref()
                    .map_or_else(|| "absent".to_owned(), ToString::to_string);
                let now = change
                    .after
                    .as_ref()
                    .map_or_else(|| "absent".to_owned(), ToString::to_string);
                writeln!(
                    stdout,
                    "{} changes from {was} to {now}",
                    change.alias
                )
                .map_err(|error| error.to_string())?;
            }
            if report.changes.is_empty() {
                writeln!(stdout, "No schema pin changes")
                    .map_err(|error| error.to_string())?;
            }
        }
        stdout.flush().map_err(|error| error.to_string())
    })?;
    Ok(())
}
