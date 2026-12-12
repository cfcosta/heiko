use std::path::Path;

use heiko_luau_plugins_host::{
    client_bundle::{pack_from_directory, standalone_contracts},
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
    let contracts = standalone_contracts(&files)?;
    let bundle = pack_from_directory(folder, &files, &contracts, &assets)?;
    std::fs::write(output, &bundle.bytes)
        .map_err(|error| format!("{}: {error}", output.display()))?;
    let digest = output.with_extension("sha256");
    std::fs::write(&digest, format!("{}\n", bundle.digest))
        .map_err(|error| format!("{}: {error}", digest.display()))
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
