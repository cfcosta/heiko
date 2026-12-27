//! Session marks are shared by the inspector, issue board and inbox.

use mlua::{Lua, Table};

const UI_KIT_SOURCE: &str =
    include_str!("../../../client/default/src/ui-kit.luau");

fn run_luau_test(script: &str) {
    let lua = Lua::new();
    let heiko_stub = lua.create_table().expect("create heiko stub");
    heiko_stub
        .set("ui", lua.create_table().expect("create ui stub"))
        .expect("set ui stub");
    let require_fn = lua
        .create_function(move |_, name: String| {
            if matches!(name.as_str(), "heiko" | "@heiko") {
                Ok(heiko_stub.clone())
            } else {
                Err(mlua::Error::RuntimeError(format!(
                    "unexpected require({name:?})"
                )))
            }
        })
        .expect("create require stub");
    lua.globals()
        .set("require", require_fn)
        .expect("set require");
    let kit: Table = lua
        .load(UI_KIT_SOURCE)
        .set_name("ui-kit.luau")
        .eval()
        .expect("evaluate client/default/src/ui-kit.luau");
    lua.globals().set("kit", kit).expect("set kit global");
    lua.load(script)
        .set_name("client_run_words_test.luau")
        .exec()
        .expect("Luau test assertions failed");
}

#[test]
fn every_session_mark_has_a_label_and_tone() {
    run_luau_test(
        r#"
        local expected = {
            { "working", "Working", "info" },
            { "failed", "Failed", "bad" },
            { "stopped", "Stopped", "neutral" },
            { "done", "Done", "good" },
        }
        for _, row in expected do
            assert(kit.run_label(row[1]) == row[2])
            assert(kit.run_tone(row[1]) == row[3])
        end
        "#,
    );
}
