use hegel::{TestCase, generators as gs};
use heiko_ui_client::{
    PackageId,
    Revision,
    contract::ServiceContract,
    imports::ServiceImport,
    operation::Resource,
    read::{RawPage, RawRecord, ReadState},
    resolve::{PublishedService, Resolutions, resolve},
};
use heiko_ui_client_luau::{Program, list_page::ListPage};
use heiko_ui_plugin::client_services::Origin;
use heiko_ui_state::{
    catalog::{Catalog, Project},
    route::Route,
    update::HostUpdate,
};
use serde_json::json;

use super::*;
use crate::{RuneScreenRunner, shell::client_page::CommandReport};

fn mounted(failed_note: Option<&str>) -> Arc<Mounted> {
    prepared(SDK_EDITOR, failed_note).unwrap()
}

const SDK_EDITOR: &str = include_str!(
    "../../../../../heiko-plugin/examples/client-sdk/project-row-editor.luau"
);

fn prepared(
    entry: &str,
    failed_note: Option<&str>,
) -> Result<Arc<Mounted>, String> {
    let package = PackageId::new("editor-layout");
    let provider = PackageId::new("task-provider");
    let schema = ServiceContract::parse_json(r#"{
      "tasks":{"version":1,"scope":"project",
        "row":{"title":"string","note":"string","done":"boolean"},
        "queries":{"list":{"returns":"rows","limit":20}},
        "commands":{"finish":{"target":"row","returns":"row","arguments":{"note":"string"}}}}}"#).unwrap();
    let pins = resolve(
        &package,
        &[],
        &[PublishedService {
            provider,
            name: "task-provider.tasks".into(),
            schema: schema.0["tasks"].clone(),
        }],
        &BTreeMap::new(),
        [(
            "tasks".into(),
            ServiceImport {
                service: "task-provider.tasks".into(),
                version: 1.try_into().unwrap(),
                queries: ["list".into()].into(),
                commands: ["finish".into()].into(),
                optional: false,
            },
        )],
        &Resolutions::new(),
    )
    .unwrap();
    let helper = include_str!(
        "../../../../../heiko-plugin/examples/client-sdk/stateful-edit.luau"
    );
    let helper = failed_note.map_or_else(
        || helper.to_owned(),
        |note| {
            helper.replace(
                "view = function(model, inputs)",
                &format!(
                    r#"view = function(model, inputs)
            if inputs.note == {note:?} then error("private payload") end"#
                ),
            )
        },
    );
    let archive = helper.replace(r#""Review ""#, r#""Archive ""#);
    let source = ListPage::load(
        Program::v1(
            package.clone(),
            BTreeMap::from([
                ("client".into(), entry.to_owned()),
                ("stateful-edit".into(), helper),
                ("archive-edit".into(), archive),
            ]),
        ),
        "client".into(),
        &pins,
    )
    .map_err(|error| error.safe_summary())?;
    Mounted::new(
        source,
        Origin {
            host: "host".into(),
            principal: "phone".into(),
            package,
        },
        "work".into(),
        1,
    )
}

fn rows(page: &Mounted, reverse: bool, updated: Option<&str>) -> ReadState {
    let order = if reverse {
        ["two", "one"]
    } else {
        ["one", "two"]
    };
    rows_with(page, &order, updated)
}

fn rows_with(
    page: &Mounted,
    order: &[&str],
    updated: Option<&str>,
) -> ReadState {
    let pin = page.source.query_pin();
    ReadState::Ready(
        Page::validate(
            page.query().clone(),
            RawPage {
                snapshot: Revision::new(if updated.is_some() {
                    "next"
                } else {
                    "initial"
                }),
                rows: order
                    .iter()
                    .copied()
                    .map(|id| {
                        let fresh = updated == Some(id);
                        RawRecord {
                            id: RecordId::new(id),
                            revision: Revision::new(if fresh {
                                "new"
                            } else {
                                "old"
                            }),
                            fields: BTreeMap::from([
                                ("title".into(), json!("Twin")),
                                (
                                    "note".into(),
                                    json!(format!(
                                        "{} {id}",
                                        if fresh { "new" } else { "old" }
                                    )),
                                ),
                                ("done".into(), json!(false)),
                            ]),
                        }
                    })
                    .collect(),
                next: None,
            },
            &pin.queries["list"],
            &pin.row,
        )
        .unwrap(),
    )
}

fn editor_control(page: &Mounted, key: &Key, name: &str) -> String {
    let live = page.live.lock().unwrap();
    let Instance::Mounted(instance) = &live.editors.instances[key] else {
        panic!("expected a mounted editor");
    };
    let local = instance
        .action
        .frame()
        .bindings
        .values()
        .find(|entry| entry.key.0 == name)
        .unwrap();
    control_id(
        &live
            .bindings
            .control_key(instance.action.id(), local)
            .unwrap(),
    )
}

fn sees(runner: &RuneScreenRunner, name: &str) -> bool {
    runner.elements().iter().any(|element| {
        !element.exiting && element.text.as_deref() == Some(name)
    })
}

fn redraw(runner: &mut RuneScreenRunner) {
    runner.invalidate();
    runner.settle();
}

fn open_page(page: &Arc<Mounted>, reverse: bool) -> RuneScreenRunner {
    let mut state = RuneShellState::new_workspace(1200.0);
    state.apply_host_update(
        &HostUpdate::catalog(Catalog {
            projects: vec![Project::new("work", "Work", [])],
            ..Default::default()
        }),
        0,
    );
    state.select_workspace_project(&"work".into());
    state.mount_client_page(page.clone()).unwrap();
    state.open_client_page(page.address()).unwrap();
    page.publish(&rows(page, reverse, None)).unwrap();
    let root_source = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, _, _, children)
    local slot = window.settings and window.settings.slot
    if slot and children[slot] then
        return ui.stack({ children[slot] })
    end
    return ui.stack({})
end }
"#;
    let root = heiko_ui_client_luau::root::Root::load(
        Program::v1(
            PackageId::new("editor-test-root"),
            [("client".into(), root_source.into())].into(),
        ),
        "client".into(),
    )
    .unwrap();
    state.install_local_root(root).unwrap();
    RuneScreenRunner::new(state, (1200.0, 840.0))
}

#[test]
fn client_page_component_failure_is_local_and_retry_uses_the_current_row() {
    let page = mounted(Some("old two"));
    let mut runner = open_page(&page, false);
    let key = |record: &str| Key {
        editor: "finish".into(),
        record: RecordId::new(record),
    };
    let valid = key("one");
    let invalid = key("two");
    for key in [&valid, &invalid] {
        runner
            .click(&format!("{}-open", key.control(&page)))
            .unwrap();
    }
    assert!(sees(&runner, "Retry editor"));
    assert!(!runner.elements().iter().any(|element| {
        element
            .text
            .as_deref()
            .is_some_and(|text| text.contains("private payload"))
    }));
    runner
        .click(&editor_control(&page, &valid, "review"))
        .unwrap();
    let save = editor_control(&page, &valid, "save");
    page.publish(&rows(&page, true, Some("two"))).unwrap();
    redraw(&mut runner);
    runner
        .click(&format!("{}-open", invalid.control(&page)))
        .unwrap();
    assert_eq!(editor_control(&page, &valid, "save"), save);
    let review = editor_control(&page, &invalid, "review");
    runner.click(&review).unwrap();
    runner
        .click(&editor_control(&page, &invalid, "save"))
        .unwrap();
    let [submission] = runner.state().pending_client_submissions() else {
        panic!("one recovered editor submission");
    };
    assert_eq!(
        submission.operation.request().target.revision.as_str(),
        "new"
    );
    assert_eq!(submission.operation.request().arguments["note"], "new two");
}

#[hegel::test(test_cases = 24)]
fn client_page_component_keeps_the_original_edit_and_routes_results_to_the_original_mount(
    tc: TestCase,
) {
    let page = mounted(None);
    let reverse = tc.draw(gs::booleans());
    let selected = if tc.draw(gs::booleans()) {
        "one"
    } else {
        "two"
    };
    let transition = tc.draw(gs::integers::<u8>().max_value(3));
    let key = |record: &str| Key {
        editor: "finish".into(),
        record: RecordId::new(record),
    };
    let chosen = key(selected);
    let sibling = key(if selected == "one" { "two" } else { "one" });
    let mut runner = open_page(&page, reverse);
    for key in [&chosen, &sibling] {
        runner
            .click(&format!("{}-open", key.control(&page)))
            .unwrap();
    }
    let sibling_review = editor_control(&page, &sibling, "review");
    runner
        .click(&editor_control(&page, &chosen, "review"))
        .unwrap();
    assert!(runner.state().pending_client_submissions().is_empty());
    page.publish(&rows(&page, !reverse, Some(selected)))
        .unwrap();
    redraw(&mut runner);
    runner
        .click(&editor_control(&page, &chosen, "save"))
        .unwrap();
    let [submission] = runner
        .state_mut()
        .take_client_submissions()
        .try_into()
        .ok()
        .unwrap();
    let command = submission.key();
    let operation = submission.operation;
    assert_eq!(operation.request().target.id, chosen.record);
    assert_eq!(operation.request().target.revision.as_str(), "old");
    assert_eq!(
        operation.request().arguments["note"],
        format!("old {selected}")
    );
    assert!(sees(&runner, "waiting"));
    assert!(
        runner
            .state()
            .report_client_command(&command, CommandReport::Admitted)
    );
    let mut active = page.clone();
    match transition {
        0 => {}
        1 => {
            runner
                .click(&format!("{}-close", chosen.control(&page)))
                .unwrap();
        }
        2 => {
            runner.state_mut().navigate_workspace(Route::inbox());
            runner.state_mut().open_client_page(page.address()).unwrap();
        }
        3 => {
            active = mounted(None);
            active
                .publish(&rows(&active, !reverse, Some(selected)))
                .unwrap();
            runner
                .state_mut()
                .replace_client_page(&page, active.clone())
                .unwrap();
        }
        _ => unreachable!(),
    }
    if transition != 0 {
        redraw(&mut runner);
        runner
            .click(&format!("{}-open", chosen.control(&active)))
            .unwrap();
        assert!(!sees(&runner, "waiting"));
    }

    let report = CommandReport::Outcome(Outcome::Conflict {
        current: Some(Resource {
            provider: operation.request().pin.provider.clone(),
            service: operation.request().pin.name.clone(),
            project: operation.request().project.clone(),
            record: heiko_ui_client::RecordRef {
                id: chosen.record.clone(),
                revision: Revision::new("new"),
            },
        }),
    });
    assert_eq!(
        runner
            .state()
            .report_client_command(&command, report.clone()),
        transition != 3
    );
    assert!(!runner.state().report_client_command(&command, report));
    redraw(&mut runner);
    assert_eq!(sees(&runner, "conflict"), transition == 0);
    if transition != 0 {
        let _ = editor_control(&active, &chosen, "review");
    }
    if transition <= 1 {
        assert_eq!(editor_control(&page, &sibling, "review"), sibling_review);
    }
    assert!(runner.state().pending_client_submissions().is_empty());
}

#[hegel::test(test_cases = 32)]
fn client_page_component_reports_only_the_accepted_native_editor_action(
    tc: TestCase,
) {
    let page = mounted(None);
    let reverse = tc.draw(gs::booleans());
    let chosen = Key {
        editor: "finish".into(),
        record: RecordId::new(if tc.draw(gs::booleans()) {
            "one"
        } else {
            "two"
        }),
    };
    let mut runner = open_page(&page, reverse);
    let programs = BTreeMap::from([("client".into(), r#"
        local ui = require("heiko").ui
        return ui.root { id = "window", render = function(window, nav, _, children)
            local slot = window.settings and window.settings.slot
            local page = (slot and children[slot]) or ui.stack({})
            return ui.window(ui.stack({
                ui.button("Cover page", nav.open_overlay("cover"), "cover-trigger"),
                page,
            }), {ui.overlay {
                id = "cover", anchor = "cover-trigger", label = "Page cover", kind = "sheet",
                content = ui.button("Uncover page", nav.dismiss_overlay("cover"), "uncover"),
            }})
        end }
    "#.to_owned())]);
    let root = heiko_ui_client_luau::root::Root::load(
        Program::v1(PackageId::new("editor-test-root"), programs),
        "client".into(),
    )
    .unwrap();
    runner.state_mut().install_local_root(root).unwrap();
    redraw(&mut runner);
    let other = Key {
        editor: "finish".into(),
        record: RecordId::new(if chosen.record.as_str() == "one" {
            "two"
        } else {
            "one"
        }),
    };
    let edit_key = |page: &Mounted| format!("{}-open", chosen.control(page));
    let center = |runner: &RuneScreenRunner, key: &str| {
        let [x, y, w, h] = runner
            .elements()
            .into_iter()
            .find(|element| {
                !element.exiting && element.key.as_deref() == Some(key)
            })
            .unwrap_or_else(|| {
                panic!(
                    "missing control {key} at {:?}; buttons {:?}",
                    runner.viewport(),
                    runner
                        .elements()
                        .iter()
                        .filter(|element| !element.exiting
                            && element.role == "button")
                        .map(|element| (&element.key, &element.label))
                        .collect::<Vec<_>>()
                )
            })
            .rect;
        (x + w / 2., y + h / 2.)
    };
    let press = |runner: &mut RuneScreenRunner, page: &Mounted, key: &str| {
        let (x, y) = center(runner, key);
        page.observe_editor_click(|| runner.click_xy(x, y))
    };
    assert!(sees(&runner, "Twin"));
    let before = {
        let live = page.live.lock().unwrap();
        (
            live.editors.rows.as_ref().unwrap().clone(),
            live.editors.generation.clone(),
        )
    };
    page.publish(&rows(&page, !reverse, Some(chosen.record.as_str())))
        .unwrap();
    let width = if tc.draw(gs::booleans()) { 390. } else { 1440. };
    runner.resize(width, 900.);
    assert!(
        page.observe_editor_click(|| {
            page.open_editor(runner.state(), &chosen, &before.0, &before.1);
        })
        .is_none()
    );
    assert!(!sees(&runner, "Review Twin"));

    let edit = edit_key(&page);
    let (x, y) = center(&runner, &edit);
    assert!(
        runner
            .hit_path(x, y)
            .unwrap()
            .split('/')
            .any(|part| part == edit)
    );
    let click_label = |runner: &mut RuneScreenRunner, label: &str| {
        let [x, y, w, h] = runner
            .elements()
            .into_iter()
            .find(|element| {
                !element.exiting
                    && element.role == "button"
                    && element.label.as_deref() == Some(label)
            })
            .unwrap_or_else(|| panic!("missing button {label}"))
            .rect;
        runner.click_xy(x + w / 2., y + h / 2.);
    };
    click_label(&mut runner, "Cover page");
    assert!(sees(&runner, "Uncover page"));
    let hit = runner.hit_path(x, y);
    assert!(
        !hit.as_deref()
            .is_some_and(|path| path.split('/').any(|part| part == edit))
    );
    assert!(
        page.observe_editor_click(|| runner.click_xy(x, y))
            .is_none()
    );
    assert!(!sees(&runner, "Review Twin"));
    if sees(&runner, "Uncover page") {
        click_label(&mut runner, "Uncover page");
    }

    let action = press(&mut runner, &page, &edit).expect("active editor");
    assert_eq!(action.record, chosen.record);
    assert_eq!(action.editor, "finish");
    assert_eq!(action.action, EditorAction::Open);
    assert_eq!(action.control, edit);
    assert!(sees(&runner, "Review Twin"));
    assert!(runner.state().pending_client_submissions().is_empty());
    assert!(
        !page
            .live
            .lock()
            .unwrap()
            .editors
            .instances
            .contains_key(&other)
    );

    let review = editor_control(&page, &chosen, "review");
    let (old_mount, old_handle) = {
        let live = page.live.lock().unwrap();
        let Instance::Mounted(instance) = &live.editors.instances[&chosen]
        else {
            panic!("expected active editor");
        };
        let mount = instance.action.id();
        let local = instance
            .action
            .frame()
            .targets
            .keys()
            .find(|local| local.key.0 == "review")
            .unwrap();
        (mount, live.bindings.handle(mount, local).unwrap())
    };
    assert!(
        page.observe_editor_click(|| {
            page.press_editor(
                runner.state_mut(),
                &other,
                old_mount,
                old_handle,
            );
        })
        .is_none()
    );
    assert!(sees(&runner, "Review Twin"));
    let clicked = press(&mut runner, &page, &review).expect("review accepted");
    assert_eq!(clicked.record, chosen.record);
    assert_eq!(clicked.action, EditorAction::Event);
    assert_eq!(clicked.control, review);
    assert!(sees(&runner, "Finish Twin"));
    assert!(runner.state().pending_client_submissions().is_empty());

    let replacement = mounted(None);
    replacement
        .publish(&rows(&replacement, reverse, None))
        .unwrap();
    runner
        .state_mut()
        .replace_client_page(&page, replacement.clone())
        .unwrap();
    redraw(&mut runner);
    assert!(
        page.observe_editor_click(|| {
            page.press_editor(
                runner.state_mut(),
                &chosen,
                old_mount,
                old_handle,
            );
        })
        .is_none()
    );
    assert!(!sees(&runner, "Finish Twin"));
    let opened =
        press(&mut runner, &replacement, &edit_key(&replacement)).unwrap();
    assert_eq!(opened.record, chosen.record);
    let close = format!("{}-close", chosen.control(&replacement));
    let closed = press(&mut runner, &replacement, &close).unwrap();
    assert_eq!(closed.record, chosen.record);
    assert_eq!(closed.action, EditorAction::Close);
    assert!(!sees(&runner, "Review Twin"));
    assert!(runner.state().pending_client_submissions().is_empty());
}

fn named_editors(
    finish: Option<&str>,
    archive: Option<&str>,
    reverse: bool,
) -> String {
    let declaration = |id: &str, helper: &str, label: Option<&str>| {
        let label = label
            .map_or_else(String::new, |value| format!("label = {value:?},"));
        format!(
            r#"h.ui.row_editor {{
            id = "{id}",
            {label}
            component = {helper},
            input_fields = {{ title = "title", note = "note" }},
            edit = {{ key = "task", source = query }},
        }}"#
        )
    };
    let mut editors = [
        declaration("finish", "edit", finish),
        declaration("archive", "archive", archive),
    ];
    if reverse {
        editors.reverse();
    }
    let start = SDK_EDITOR.find("    editors = {").unwrap();
    format!(
        r#"{}    editors = {{ {}, {} }},
}}
"#,
        SDK_EDITOR[..start].replace(
            "local edit = require(\"stateful-edit\")",
            "local edit = require(\"stateful-edit\")\nlocal archive = require(\"archive-edit\")",
        ),
        editors[0], editors[1]
    )
}

fn editor_button(runner: &RuneScreenRunner, key: &str) -> rune::ElementInfo {
    runner
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing named editor button {key}"))
}

fn click_editor_button(runner: &mut RuneScreenRunner, key: &str) {
    let [x, y, w, h] = editor_button(runner, key).rect;
    runner.click_xy(x + w / 2., y + h / 2.);
}

fn editor_preview_root(runner: &mut RuneScreenRunner) {
    let root = heiko_ui_client_luau::root::Root::load(
        Program::v1(
            PackageId::new("named-editor-test"),
            BTreeMap::from([(
                "client".into(),
                r#"
                local ui = require("heiko").ui
                return ui.root { id = "window", render = function(window, _, _, children)
                    local slot = window.settings and window.settings.slot
                    if slot and children[slot] then
                        return ui.stack({children[slot]})
                    end
                    return ui.stack({})
                end }
            "#
                .to_owned(),
            )]),
        ),
        "client".into(),
    )
    .unwrap();
    runner.state_mut().install_local_root(root).unwrap();
    redraw(runner);
}

#[hegel::test(test_cases = 40)]
fn client_page_component_names_keep_keyboard_and_pointer_actions_bound_to_the_editor(
    tc: TestCase,
) {
    let reverse = tc.draw(gs::booleans());
    let reverse_rows = tc.draw(gs::booleans());
    let single_row = tc.draw(gs::booleans());
    let width = if tc.draw(gs::booleans()) { 390. } else { 1440. };
    let archive = if tc.draw(gs::booleans()) {
        "Tarefa de arquivo"
    } else {
        "Vorgang in das abgeschlossene Archiv verschieben und später wiederfinden"
    };
    let page = prepared(
        &named_editors(Some("Edit task"), Some(archive), reverse),
        None,
    )
    .unwrap();
    let mut runner = open_page(&page, reverse_rows);
    if single_row {
        page.publish(&rows_with(&page, &["one"], None)).unwrap();
    }
    editor_preview_root(&mut runner);
    runner.resize(width, 900.);

    let record = RecordId::new(if !single_row && reverse_rows {
        "two"
    } else {
        "one"
    });
    let key = |editor: &str| Key {
        editor: editor.into(),
        record: record.clone(),
    };
    let finish = key("finish");
    let store = key("archive");
    let open =
        |key: &Key, page: &Mounted| format!("{}-open", key.control(page));
    for (key, label) in [(&finish, "Edit task"), (&store, archive)] {
        let actual = editor_button(&runner, &open(key, &page));
        assert_eq!(actual.label.as_deref(), Some(label));
        assert_eq!(actual.role, "button");
        assert!(actual.focusable);
        assert!(sees(&runner, label));
        assert!(actual.rect[0] + actual.rect[2] <= width + 1., "{actual:?}");
    }

    click_editor_button(&mut runner, &open(&finish, &page));
    assert!(sees(&runner, "Review Twin"));
    assert!(!sees(&runner, "Archive Twin"));
    click_editor_button(
        &mut runner,
        &format!("{}-close", finish.control(&page)),
    );
    assert!(!sees(&runner, "Review Twin"));

    let press_key = |runner: &mut RuneScreenRunner, key| {
        runner.send_key(rune::KeyEvent {
            key,
            mods: rune::Mods::default(),
        });
    };
    let archive_key = open(&store, &page);
    for _ in 0..10 {
        if editor_button(&runner, &archive_key).focused {
            break;
        }
        press_key(&mut runner, rune::Key::Tab);
    }
    assert!(editor_button(&runner, &archive_key).focused);
    press_key(&mut runner, rune::Key::Enter);
    assert!(sees(&runner, "Archive Twin"));
    assert!(!sees(&runner, "Review Twin"));
    assert!(runner.state().pending_client_submissions().is_empty());

    let stale = {
        let live = page.live.lock().unwrap();
        (
            live.editors.rows.as_ref().unwrap().clone(),
            live.editors.generation.clone(),
        )
    };
    let replacement = prepared(
        &named_editors(Some("Revise task"), Some(archive), !reverse),
        None,
    )
    .unwrap();
    replacement
        .publish(&rows(&replacement, !reverse_rows, None))
        .unwrap();
    runner
        .state_mut()
        .replace_client_page(&page, replacement.clone())
        .unwrap();
    redraw(&mut runner);
    let old_key = open(&finish, &page);
    assert_eq!(open(&finish, &replacement), old_key);
    assert_eq!(
        editor_button(&runner, &old_key).label.as_deref(),
        Some("Revise task")
    );
    assert!(
        page.observe_editor_click(|| {
            page.open_editor(runner.state(), &finish, &stale.0, &stale.1);
        })
        .is_none()
    );
    assert!(!sees(&runner, "Review Twin"));
    click_editor_button(&mut runner, &old_key);
    assert!(sees(&runner, "Review Twin"));
    assert!(!sees(&runner, "Archive Twin"));
    assert!(runner.state().pending_client_submissions().is_empty());
}

#[test]
fn client_page_component_named_editor_retry_and_invalid_labels() {
    for (one, two, reason) in [
        (
            Some("Edit"),
            None,
            "multiple row editors require distinct labels",
        ),
        (
            Some("Edit"),
            Some(" edit "),
            "multiple row editors require distinct labels",
        ),
        (Some("  "), Some("Archive"), "a row editor label must have"),
        (
            Some(&"x".repeat(81)),
            Some("Archive"),
            "a row editor label must have",
        ),
    ] {
        let err = prepared(&named_editors(one, two, false), None)
            .err()
            .unwrap();
        assert!(err.contains(reason), "{err}");
    }

    let page = prepared(
        &named_editors(Some("Revise task"), Some("Archive task"), false),
        Some("old two"),
    )
    .unwrap();
    let mut runner = open_page(&page, false);
    editor_preview_root(&mut runner);
    let key = Key {
        editor: "archive".into(),
        record: RecordId::new("two"),
    };
    let button = format!("{}-open", key.control(&page));
    click_editor_button(&mut runner, &button);
    assert_eq!(
        editor_button(&runner, &button).label.as_deref(),
        Some("Retry Archive task")
    );
    assert!(!sees(&runner, "Archive Twin"));
    page.publish(&rows(&page, true, Some("two"))).unwrap();
    redraw(&mut runner);
    click_editor_button(&mut runner, &button);
    assert!(sees(&runner, "Archive Twin"));
    assert!(runner.state().pending_client_submissions().is_empty());
}
