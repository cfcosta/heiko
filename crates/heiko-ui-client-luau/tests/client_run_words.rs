//! The client's side of the run-state contract: the nine words the host
//! sends (`RunDisplay::word` in heiko-ui-state, pinned there) and how
//! `ui-kit.luau` groups them for the screens that tell fewer apart.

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

/// Every word the host sends has a group, a label, a tone, and the
/// marks the issues board and the inbox draw for it.
#[test]
fn every_run_word_is_grouped() {
    run_luau_test(
        r#"
        -- word, group, label, tone, board mark, inbox mark
        local expected = {
            { "working", "working", "Working", "info", "working", "working" },
            { "asks", "waiting", "Waiting", "warn", "asks", "asks" },
            { "ready", "waiting", "Waiting", "warn", "ready", "ready" },
            { "flagged", "waiting", "Waiting", "warn", "asks", "failed" },
            { "held", "waiting", "Waiting", "warn", "asks", "ready" },
            { "failed", "failed", "Failed", "bad", "failed", "failed" },
            { "stopped", "stopped", "Stopped", "neutral", "stopped", "stopped" },
            { "landed", "done", "Done", "good", "done", "ready" },
            { "done", "done", "Done", "good", "done", "done" },
        }
        for _, row in expected do
            local word = row[1]
            local function same(what, got, want)
                assert(got == want, word .. " " .. what .. ": got " .. tostring(got) .. ", want " .. want)
            end
            same("group", kit.run_group(word), row[2])
            same("label", kit.run_label(word), row[3])
            same("tone", kit.run_tone(word), row[4])
            same("board mark", kit.run_group(word, "board"), row[5])
            same("inbox mark", kit.run_group(word, "inbox"), row[6])
        end
        "#,
    );
}

/// The words the shell sent before there was one set are not words:
/// nothing reads them as a synonym.
#[test]
fn an_old_synonym_is_no_word() {
    run_luau_test(
        r#"
        for _, old in { "running", "waiting", "ask", "ready_to_land", "Working", "Finished", "" } do
            assert(kit.run_group(old) == "stopped", old .. " read as " .. kit.run_group(old))
            assert(kit.run_group(old, "board") == "stopped", old)
            assert(kit.run_group(old, "inbox") == "stopped", old)
            assert(kit.run_tone(old) == "neutral", old)
        end
        "#,
    );
}
