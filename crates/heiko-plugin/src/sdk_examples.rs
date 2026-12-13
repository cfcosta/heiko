//! Canonical client authoring examples shipped with the CLI.

const EXAMPLES: &[(&str, &str)] = &[
    (
        "contract",
        include_str!("../examples/client-sdk/contract.luau"),
    ),
    (
        "provider",
        include_str!("../examples/client-sdk/provider.luau"),
    ),
    (
        "provider-manifest",
        include_str!("../examples/client-sdk/provider.toml"),
    ),
    (
        "external-layout",
        include_str!("../examples/client-sdk/external-layout.luau"),
    ),
    (
        "checklist-test",
        include_str!("../examples/client-sdk/checklist-test.luau"),
    ),
    (
        "preview-fixture",
        include_str!("../examples/client-sdk/preview.json"),
    ),
    ("status", include_str!("../examples/client-sdk/status.luau")),
    (
        "composer",
        include_str!("../examples/client-sdk/composer.luau"),
    ),
    ("root", include_str!("../examples/client-sdk/root.luau")),
    (
        "contributions",
        include_str!("../examples/client-sdk/contributions.luau"),
    ),
    (
        "stateful-edit",
        include_str!("../examples/client-sdk/stateful-edit.luau"),
    ),
    (
        "project-row-editor",
        include_str!("../examples/client-sdk/project-row-editor.luau"),
    ),
    (
        "row-editor-contract",
        include_str!("../examples/client-sdk/row-editor-contract.luau"),
    ),
    (
        "row-editor-provider",
        include_str!("../examples/client-sdk/row-editor-provider.luau"),
    ),
    (
        "row-editor-preview",
        include_str!("../examples/client-sdk/row-editor-preview.json"),
    ),
    (
        "row-editor-test",
        include_str!("../examples/client-sdk/row-editor-test.luau"),
    ),
    (
        "commands",
        include_str!("../examples/client-sdk/commands.txt"),
    ),
];

pub fn show(name: Option<&str>) -> Result<(), String> {
    if let Some(name) = name {
        let source = EXAMPLES
            .iter()
            .find_map(|(id, source)| (*id == name).then_some(source))
            .ok_or_else(|| format!("unknown SDK example {name:?}"))?;
        print!("{source}");
    } else {
        for (name, _) in EXAMPLES {
            println!("heiko-plugin examples {name}");
        }
    }
    Ok(())
}
