use std::path::Path;

use heiko_luau_plugins_host::{
    client_bundle::{pack_from_directory, standalone_contracts},
    runtime::{Files, PLUGIN},
};
use heiko_ui_client::bundle::{Pin, Verified};
use heiko_ui_client_luau::{
    Cancellation,
    bundle::{Approval, load_contributions},
};

mod publication;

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
    let contracts = standalone_contracts(&files)?;
    let bundle = pack_from_directory(folder, &files, &contracts, &assets)?;
    let archive = Verified::verify(&bundle.bytes, &bundle.digest)?;
    validate_archive(&archive)?;
    publication::publish(output, &bundle)
}

fn validate_archive(archive: &Verified) -> Result<(), String> {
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
    let collection =
        load_contributions(archive, &approval, &Cancellation::default())
            .map_err(|error| {
                format!("{}: {}", metadata.entry, error.safe_summary())
            })?;
    if collection.contributions().is_empty() {
        return Err(format!(
            "{}: the entry declares no public contributions",
            metadata.entry
        ));
    }
    Ok(())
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
