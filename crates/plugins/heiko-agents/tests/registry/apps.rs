//! Real package compiler, fresh Luau VMs and durable per-agent storage.

use std::collections::BTreeMap;

use heiko_ui_plugin::agents::apps::{App, Export, Publish, Submit};
use serde_json::json;

use super::Fixture;

const LIST: &str = r#"
local ui = require("heiko").ui
return {
    init = function() return {items = array({})} end,
    update = function(data, action, args, fields)
        assert(action == "append" and args.list == "private")
        table.insert(data.items, fields.text)
        return data
    end,
    view = function(data)
        return {title="Notes", pages={{
            title="All",
            body=ui.stack({
                ui.heading("My notes"),
                ui.input("text",{placeholder="Write something"}),
                ui.button("Save", "append", {list="private"}, "primary"),
                ui.card(data.items),
            })
        }}}
    end,
}
"#;

fn publish(code: &str, base: Option<&App>) -> Publish {
    Publish {
        app: "notes".to_string().try_into().unwrap(),
        base: base.map(|a| a.target.version),
        files: BTreeMap::from([("app.luau".into(), code.into())])
            .try_into()
            .unwrap(),
    }
}

fn submit(app: &App, text: &str) -> Submit {
    Submit {
        target: app.target.clone(),
        page: 1.try_into().unwrap(),
        button: 1.try_into().unwrap(),
        fields: BTreeMap::from([(
            "text".into(),
            text.to_owned().try_into().unwrap(),
        )]),
    }
}

#[test]
fn replacement_and_rollback_keep_edits_across_restarts() {
    heiko_testing::block_on_io(async {
        let home = tempfile::tempdir().unwrap();
        let f = Fixture::open(home.path()).await;
        let r = &f.registry;
        let first = r.publish_app(f.id, publish(LIST, None)).await.unwrap();
        let text = "]]\nreturn require('agent') --";
        let edited = r.submit_app(f.id, submit(&first, text)).await.unwrap();
        assert!(
            r.submit_app(f.id, submit(&first, "late retry"))
                .await
                .is_err()
        );
        let next = LIST.replace("My notes", "New layout");
        let updated = r
            .publish_app(f.id, publish(&next, Some(&edited)))
            .await
            .unwrap();
        assert!(updated.can_revert);
        let edited = r
            .submit_app(f.id, submit(&updated, "after update"))
            .await
            .unwrap();
        let other = Fixture::open(home.path()).await;
        let r = &other.registry;
        assert_eq!(r.apps(f.id).await.unwrap(), vec![edited.clone()]);
        let original = r.revert_app(f.id, edited.target).await.unwrap();
        let read = r.read_app(f.id, &original.target.app).await.unwrap();
        assert_eq!(read["data"]["items"], json!([text, "after update"]));
        assert_eq!(read["files"]["app.luau"], LIST);
    });
}

#[test]
fn rejects_unusable_replacements_and_failed_interactions_before_writing() {
    heiko_testing::block_on_io(async {
        let home = tempfile::tempdir().unwrap();
        let f = Fixture::open(home.path()).await;
        let r = &f.registry;
        let first = r.publish_app(f.id, publish(LIST, None)).await.unwrap();
        let mut tests = publish(LIST, Some(&first));
        let mut files =
            BTreeMap::from([("app.luau".to_owned(), LIST.to_owned())]);
        files.insert(
            "tests/check.luau".into(),
            r#"
            local t=require("heiko").test
            t.case("export works",function() error("missing column") end)
        "#
            .into(),
        );
        tests.files = files.try_into().unwrap();
        let failure = r.publish_app(f.id, tests).await.unwrap_err().to_string();
        assert!(failure.contains("missing column"), "{failure}");
        let missing =
            LIST.replace("ui.card(data.items)", r#"ui.csv("Export","all")"#);
        assert!(
            r.publish_app(f.id, publish(&missing, Some(&first)))
                .await
                .unwrap_err()
                .to_string()
                .contains("requires export")
        );
        let incompatible =
            LIST.replace("ui.card(data.items)", "ui.card(data.address.items)");
        assert!(
            r.publish_app(f.id, publish(&incompatible, Some(&first)))
                .await
                .is_err()
        );
        let bad_update = LIST.replace(
            "table.insert(data.items, fields.text)",
            "data.items = { {piece='secret'} }",
        );
        let live = r
            .publish_app(f.id, publish(&bad_update, Some(&first)))
            .await
            .unwrap();
        assert!(
            r.submit_app(f.id, submit(&live, "should not commit"))
                .await
                .is_err()
        );
        let reopened = Fixture::open(home.path()).await;
        assert_eq!(reopened.registry.apps(f.id).await.unwrap(), vec![live]);
    });
}

#[test]
fn one_edition_accepts_exactly_one_writer_and_only_its_own_fields() {
    heiko_testing::block_on_io(async {
        let home = tempfile::tempdir().unwrap();
        let f = Fixture::open(home.path()).await;
        let r = &f.registry;
        let first = r.publish_app(f.id, publish(LIST, None)).await.unwrap();
        let mut wrong = submit(&first, "ignored");
        wrong
            .fields
            .insert("url".into(), "foreign".to_owned().try_into().unwrap());
        assert!(r.submit_app(f.id, wrong).await.is_err());
        let mut wrong = submit(&first, "ignored");
        wrong.button = 2.try_into().unwrap();
        assert!(r.submit_app(f.id, wrong).await.is_err());
        let (a, b) = tokio::join!(
            r.submit_app(f.id, submit(&first, "A")),
            r.submit_app(f.id, submit(&first, "B"))
        );
        assert_ne!(a.is_ok(), b.is_ok());
        let read = r.read_app(f.id, &first.target.app).await.unwrap();
        assert_eq!(
            read["data"]["items"],
            if a.is_ok() {
                json!(["A"])
            } else {
                json!(["B"])
            }
        );
        assert!(r.publish_app(f.id, publish(LIST, None)).await.is_err());
        assert!(
            r.publish_app(f.id, publish(LIST, Some(&first)))
                .await
                .is_err()
        );
    });
}

#[test]
fn an_unchanged_field_uses_the_initial_value_and_an_explicit_empty_edit_clears_it()
 {
    heiko_testing::block_on_io(async {
        let home = tempfile::tempdir().unwrap();
        let f = Fixture::open(home.path()).await;
        let r = &f.registry;
        let code = LIST.replace("placeholder=", "initial='Ada',placeholder=");
        let first = r.publish_app(f.id, publish(&code, None)).await.unwrap();
        let mut untouched = submit(&first, "");
        untouched.fields.clear();
        let second = r.submit_app(f.id, untouched).await.unwrap();
        r.submit_app(f.id, submit(&second, "")).await.unwrap();
        let read = r.read_app(f.id, &first.target.app).await.unwrap();
        assert_eq!(read["data"]["items"], json!(["Ada", ""]));
    });
}

#[test]
fn exports_are_read_only_snapshots_resolved_from_the_visible_version() {
    heiko_testing::block_on_io(async {
        let home = tempfile::tempdir().unwrap();
        let f = Fixture::open(home.path()).await;
        let r = &f.registry;
        let source = LIST
            .replace(
                "ui.card(data.items),",
                r#"
            ui.csv("Download", "notes", {first=1}),
        "#,
            )
            .replace(
                "    view = function",
                r#"
            export = function(data, action, args)
                assert(action == "notes")
                local note = table.remove(data.items, args.first)
                return { columns={"Note"}, rows={{note}} }
            end,
            view = function"#,
            );
        let first = r.publish_app(f.id, publish(&source, None)).await.unwrap();
        let edited =
            r.submit_app(f.id, submit(&first, "Olá, Jo")).await.unwrap();
        let request = |app: &App, n| Export {
            target: app.target.clone(),
            page: 1.try_into().unwrap(),
            download: std::num::NonZeroU16::new(n).unwrap(),
        };
        assert!(r.export_app(f.id, request(&first, 1)).await.is_err());
        assert!(r.export_app(f.id, request(&edited, 2)).await.is_err());
        for _ in 0..2 {
            let sheet = r.export_app(f.id, request(&edited, 1)).await.unwrap();
            assert_eq!(sheet.csv(), "\"Note\"\r\n\"Olá, Jo\"\r\n");
        }
        assert_eq!(r.apps(f.id).await.unwrap(), vec![edited]);
    });
}

#[test]
fn only_one_returned_table_can_replace_records_or_supply_an_export() {
    heiko_testing::block_on_io(async {
        let home = tempfile::tempdir().unwrap();
        let f = Fixture::open(home.path()).await;
        let source = r#"
local ui = require("heiko").ui
return {
    init = function()
        text({debug=true})
        return {note="original"}
    end,
    update = function(data, action, args, fields)
        if fields.text == "extra" then return data, {saved=true} end
        if fields.text == "nil" then return nil, {saved=true} end
        if fields.text == "deep" then
            local d = 1
            for i=1,126 do d = {d} end
            return d
        end
        text({debug=true})
    end,
    export = function()
        text({columns={"Note"},rows={{"debug"}}})
    end,
    view = function()
        local view = {title="Notes", pages={{title="All", body=ui.stack({
            ui.input("text"), ui.button("Save","save"), ui.csv("Export","all")
        })}}}
        return view
    end,
}
"#;
        let r = &f.registry;
        for bad in [
            source.replace(r#"return {note="original"}"#, "return nil"),
            source.replace("return view", "return view, nil"),
        ] {
            assert!(r.publish_app(f.id, publish(&bad, None)).await.is_err());
        }
        let live = r.publish_app(f.id, publish(source, None)).await.unwrap();
        for input in ["extra", "nil", "debug", "deep"] {
            let result = r.submit_app(f.id, submit(&live, input)).await;
            assert!(result.is_err(), "{input}");
        }
        let export = Export {
            target: live.target.clone(),
            page: 1.try_into().unwrap(),
            download: 1.try_into().unwrap(),
        };
        assert!(r.export_app(f.id, export).await.is_err());
        let reopened = Fixture::open(home.path()).await;
        let read = reopened
            .registry
            .read_app(f.id, &live.target.app)
            .await
            .unwrap();
        assert_eq!(read["data"], json!({"note":"original"}));
        assert_eq!(read["app"]["target"], json!(live.target));
    });
}
