//! Loads a named fixture for an authoring window without using active plugins.

use std::{fs, path::Path};

use heiko_demo::screen_harness::preview::{Connection, Preview};
use heiko_luau_plugins_host::{client_fixture::Package, packages};

pub fn open(
    folder: &Path,
    fixture: &str,
    viewport: (f32, f32),
    connection: Connection,
    headless: bool,
    click: Option<(f32, f32)>,
) -> Result<(), String> {
    let fixture = folder.join("preview").join(format!("{fixture}.json"));
    let source = fs::read_to_string(&fixture)
        .map_err(|error| format!("{}: {error}", fixture.display()))?;
    let spec = serde_json::from_str(&source)
        .map_err(|error| format!("{}: {error}", fixture.display()))?;
    let files = packages::read(folder)?;
    if files.client.is_none() {
        return Err(format!(
            "{}: no client presentation",
            folder.join("heiko.toml").display()
        ));
    }
    let diagnostics = heiko_plugin::client_check::check(folder, &files);
    if !diagnostics.is_empty() {
        return Err(diagnostics
            .into_iter()
            .map(|diagnostic| format!("{}: {diagnostic}", folder.display()))
            .collect::<Vec<_>>()
            .join("\n"));
    }
    let package = Package::preview(&files, folder)
        .map_err(|error| format!("{}: {error}", folder.display()))?;
    let (preview, state) = Preview::open(&package, spec, connection, viewport)
        .map_err(|error| format!("{}: {error}", fixture.display()))?;
    if headless {
        println!("{}", preview.headless(state, viewport, click)?);
        Ok(())
    } else {
        preview.window(state, viewport)
    }
}
