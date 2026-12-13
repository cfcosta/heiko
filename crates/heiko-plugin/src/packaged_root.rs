use std::path::Path;

use heiko_luau_plugins_host::{
    client_bundle::{
        pack_from_directory,
        public_exports,
        standalone_contracts,
    },
    client_fixture::PIN_FILE,
    client_pins::SchemaPins,
    runtime::{Files, PLUGIN},
};

pub(super) fn pack(folder: &Path, output: &Path) -> Result<(), String> {
    let files = Files::read(folder, PLUGIN)?;
    let assets = match std::fs::read_to_string(folder.join("client-assets.txt"))
    {
        Ok(list) => list
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Vec::new()
        }
        Err(error) => return Err(format!("client-assets.txt: {error}")),
    };
    let contracts = standalone_contracts(&files)
        .map_err(|error| standalone_error(folder, &files, error))?;
    let bundle = pack_from_directory(folder, &files, &contracts, &assets)?;
    let archive = heiko_ui_client::bundle::Verified::verify(
        &bundle.bytes,
        &bundle.digest,
    )?;
    if let Some(diagnostic) =
        heiko_plugin::client_check::archive_descriptor(&archive)
    {
        return Err(diagnostic.to_string());
    }
    std::fs::write(output, &bundle.bytes)
        .map_err(|error| format!("{}: {error}", output.display()))?;
    let digest = output.with_extension("sha256");
    std::fs::write(&digest, format!("{}\n", bundle.digest))
        .map_err(|error| format!("{}: {error}", digest.display()))
}

fn standalone_error(folder: &Path, files: &Files, error: String) -> String {
    let Some(manifest) = &files.manifest.client else {
        return error;
    };
    let Ok((_, exports)) = public_exports(files) else {
        return error;
    };
    let external = manifest
        .imports
        .iter()
        .filter(|(_, request)| {
            !request.optional
                && !exports.iter().any(|export| export.name == request.service)
        })
        .map(|(alias, request)| format!("{alias} ({})", request.service))
        .collect::<Vec<_>>();
    if external.is_empty() {
        return format!(
            "{error}. Run `heiko-plugin check .` to inspect the package."
        );
    }

    let lock = folder.join(PIN_FILE);
    let pin = if !lock.exists() {
        format!(
            "Missing {PIN_FILE}. Run `heiko-plugin pin-client . --provider <provider-folder>` with a matching provider."
        )
    } else {
        match SchemaPins::load(&lock, &manifest.imports) {
            Ok(_) => "The public lock provides offline schema information. Installation checks it against the approved provider.".to_owned(),
            Err(error) => format!("The public lock is invalid or stale ({error}). Run `heiko-plugin pin-client . --provider <provider-folder> --update` and review the changes."),
        }
    };
    format!(
        "Standalone packs require local exports for required imports. {} requires external provider resolution. {pin} Install and approve the matching provider in Heiko, then run `heiko-plugin install .`.",
        external.join(", ")
    )
}

pub(super) fn check() -> Result<String, String> {
    let viewport = (960.0, 600.0);
    let mut state = heiko_ui_rune::RuneShellState::new_workspace(viewport.0);
    state.window_size = viewport;
    let digest = heiko_ui_rune::shell::packaged_root::activate(&mut state)?;
    let runner = heiko_ui_rune::RuneScreenRunner::new(state, viewport);
    if !runner
        .elements()
        .iter()
        .any(|element| element.key.as_deref() == Some("luau-window-root"))
    {
        return Err("the packaged Luau root did not render".to_owned());
    }
    Ok(digest)
}
