//! The renderer draws with the kit: its sources hold no design values of
//! their own, not even a raw `rems(...)` (ADR 0017, ADR 0075).

#[test]
fn only_the_kit_holds_the_renderers_design_values() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let found = heiko_ui_kit::design::check_strict(&src, &[]);
    assert!(found.is_empty(), "{}", found.join("\n"));
}
