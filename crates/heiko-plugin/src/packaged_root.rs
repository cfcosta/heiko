pub(super) fn check() -> Result<String, String> {
    let viewport = (960.0, 600.0);
    let mut state = heiko_ui_rune::RuneShellState::new_workspace(viewport.0);
    state.window_size = viewport;
    let digest = heiko_ui_rune::shell::root::activate(&mut state)?;
    let runner = heiko_ui_rune::RuneScreenRunner::new(state, viewport);
    if !runner
        .elements()
        .iter()
        .any(|element| element.key.as_deref() == Some("luau-window-root"))
    {
        return Err("the embedded Luau root did not render".to_owned());
    }
    Ok(digest)
}
