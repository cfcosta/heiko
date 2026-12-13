use super::*;

const ROOT: &str = r#"
local ui = require("heiko").ui
local size = COUNT
local eager = EAGER
local removed = size - 18
local function id(number)
    return "entry-" .. tostring(number)
end
return ui.root { id = "window", render = function(window, nav)
    local revision = #window.navigation.runs
    local inserted = revision >= 3
    local deleted = revision >= 4
    local late = revision == 4
    local count = size + (if inserted then 1 else 0) - (if deleted then 1 else 0)
    local bytes = 0
    local function transcript()
        local data = string.rep("content ", 128)
        bytes += #data
        return data
    end
    local cached = {}
    if eager then
        for i = 1, count do cached[i] = transcript() end
    end
    local function row_id(rank)
        if not inserted then return id(rank) end
        if rank == 0 then return "inserted" end
        local original = rank - 1
        if deleted and not late and original >= removed then original += 1 end
        return id(original)
    end
    local function locate(key)
        if key == "inserted" then return if inserted then 0 else nil end
        local index = tonumber(string.sub(key, 7))
        if not index or (deleted and index == removed) then return nil end
        if inserted then index += 1 end
        if deleted and index > removed then index -= 1 end
        return index
    end
    local list = ui.virtual_list({
        key = "transcript", count = count, revision = tostring(revision),
        locate = locate,
        read_rows = function(start, length)
            local rows = {}
            for rank = start, start + length - 1 do
                local data = cached[rank + 1] or transcript()
                assert(#data == 1024)
                local id = row_id(rank)
                rows[#rows + 1] = { id = id, content = ui.button(id, nav.go({
                    route = "inbox", done = false, item = id,
                }), "open") }
            end
            return { revision = tostring(if late then 3 else revision), rows = rows }
        end,
    }, window.virtual_lists.transcript)
    return ui.stack({ui.text("Read bytes " .. tostring(bytes)), list})
end }
"#;

const SCROLLER: &str = "client-list-transcript";
const LIMIT: usize = 65 * 1024;

fn fixture(count: usize, eager: bool) -> RuneScreenRunner {
    let source = ROOT
        .replace("COUNT", &count.to_string())
        .replace("EAGER", if eager { "true" } else { "false" });
    let mut roots = Roots::default();
    roots
        .register_luau(
            identity("virtual-rows"),
            1,
            [("client".into(), source)].into(),
            "client".into(),
        )
        .unwrap();
    let mut state = workspace(719.);
    add_revision(&mut state, 2);
    RuneScreenRunner::with_root(
        state,
        (719., 504.),
        &roots,
        &choice("virtual-rows"),
    )
    .unwrap()
}

fn read_bytes(runner: &RuneScreenRunner) -> usize {
    runner
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .find_map(|element| {
            element
                .text
                .as_deref()?
                .strip_prefix("Read bytes ")?
                .parse()
                .ok()
        })
        .expect("read a real bounded Luau root")
}

fn current(runner: &RuneScreenRunner) -> Arc<Mutex<Live>> {
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("installed root")
    };
    Arc::clone(live)
}

fn bounded(runner: &RuneScreenRunner) {
    let bytes = read_bytes(runner);
    assert!((1024..LIMIT).contains(&bytes), "{bytes} source bytes");
    let elements = runner.elements();
    let rows = elements
        .iter()
        .filter(|el| el.role == "listitem" && !el.exiting)
        .count();
    let nodes = elements
        .iter()
        .filter(|el| {
            el.path.contains("client-list-rows-transcript") && !el.exiting
        })
        .count();
    assert!((1..=32).contains(&rows), "{rows} materialized list items");
    assert!(
        (1..=120).contains(&nodes),
        "{nodes} materialized Rune nodes"
    );
    let mut labels = std::collections::BTreeSet::new();
    for button in elements.iter().filter(|el| {
        !el.exiting
            && el.role == "button"
            && el.path.contains("client-list-rows-transcript")
    }) {
        assert!(
            labels.insert(button.label.as_deref()),
            "duplicate visible row"
        );
    }
}

fn revise(runner: &mut RuneScreenRunner, number: usize) {
    add_revision(runner.state_mut(), number);
    runner.invalidate();
    runner.settle();
}

fn add_revision(state: &mut RuneShellState, number: usize) {
    state.apply_host_update(
        &HostUpdate::Run(Box::new(
            RunView::new(
                RunId(format!("revision-{number}").into()),
                "Source revision",
                "coder",
                "model",
            )
            .in_project("work", "work"),
        )),
        0,
    );
}

fn named(runner: &RuneScreenRunner, id: usize) -> Option<ElementInfo> {
    let label = format!("entry-{id}");
    runner.elements().into_iter().find(|el| {
        !el.exiting
            && el.role == "button"
            && el.label.as_deref() == Some(label.as_str())
    })
}

#[test]
fn client_virtual_rows_bounds_reads_and_keeps_the_scrolled_semantic_anchor() {
    for size in [201, 10_000] {
        let mut runner = fixture(size, false);
        bounded(&runner);
        runner.scroll_to_y(SCROLLER, (size * 48) as f32);
        bounded(&runner);
        assert!(named(&runner, size - 1).unwrap().visible[3] > 0.0);
        runner.scroll_to_y(SCROLLER, ((size - 20) * 48 + 13) as f32);
        bounded(&runner);

        let focus_id = size - 18;
        let focus = named(&runner, focus_id).expect("middle row");
        let key = focus.key.unwrap();
        assert!(runner.accessibility_action(
            &key,
            rune::accesskit::Action::Focus,
            None
        ));
        assert!(named(&runner, focus_id).unwrap().focused);
        let anchor_id = size - 20;
        let relative_top = |runner: &RuneScreenRunner| {
            let viewport = runner
                .elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some(SCROLLER))
                .unwrap();
            let row = named(runner, anchor_id).expect("semantic anchor");
            row.rect[1] - viewport.rect[1]
        };
        let top = relative_top(&runner);
        assert!(top < -5.0, "{top}");
        let live = current(&runner);
        let captured = {
            let live = live.lock().unwrap();
            let old = live.rendered.as_ref().unwrap();
            let local = old
                .frame
                .base_controls
                .iter()
                .find(|key| {
                    key.entity.as_ref().is_some_and(|id| {
                        id.as_str() == format!("entry-{focus_id}")
                    })
                })
                .unwrap();
            live.registry.handle(old.mount, local).unwrap()
        };
        revise(&mut runner, 3);
        assert!((relative_top(&runner) - top).abs() <= 1.0);
        {
            let live = live.lock().unwrap();
            let frame = live.rendered.as_ref().unwrap();
            assert!(live.registry.resolve(&frame.owner, captured).is_none());
        }
        runner.resize(720., 504.);
        bounded(&runner);
        let focus = named(&runner, focus_id).expect("same row");
        assert_eq!(focus.key.as_deref(), Some(key.as_str()));
        assert!(focus.focused);
        assert!((relative_top(&runner) - top).abs() <= 1.0);

        revise(&mut runner, 4);
        assert!(
            named(&runner, focus_id).is_none(),
            "late page must not install"
        );
        let before =
            runner.state().with_workspace(|state| state.route().clone());
        live.lock().unwrap().activate(
            runner.state_mut(),
            captured,
            Source::Pointer,
        );
        assert_eq!(
            runner.state().with_workspace(|state| state.route().clone()),
            before
        );
        revise(&mut runner, 5);
        bounded(&runner);
        assert!(
            named(&runner, focus_id).is_none(),
            "deleted row must not reappear"
        );
        assert!(
            runner
                .elements()
                .iter()
                .all(|el| !el.focused || el.role != "button")
        );
        runner.scroll_to_y(SCROLLER, (size * 48) as f32);
        let last = named(&runner, size - 1).expect("latest exact last row");
        let last_key = last.key.unwrap();
        runner.click(&last_key).unwrap();
        let wire_route = runner.state().with_workspace(|state| {
            heiko_ui_client::route::Route::from(state.route())
        });
        assert!(
            matches!(wire_route, heiko_ui_client::route::Route::Inbox { item: Some(ref item), .. } if *item == format!("entry-{}", size - 1)),
            "{wire_route:?}"
        );
    }
}

#[test]
fn client_virtual_rows_read_bound_detects_eager_slicing_and_plain_stack_overflow()
 {
    let eager = fixture(201, true);
    assert_eq!(read_bytes(&eager), 201 * 1024);
    assert!(read_bytes(&eager) > LIMIT);
    let source = r#"
        local ui = require("heiko").ui
        return ui.root { id = "window", render = function()
            return ui.stack(table.create(201, "would be truncated"))
        end }
    "#;
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("overflow"),
            [("client".into(), source.into())].into(),
        ),
        "client".into(),
    )
    .unwrap();
    let error = root
        .render(&serde_json::json!({}))
        .err()
        .expect("explicit error");
    assert!(error.message.contains("child limit"), "{error:?}");
    assert!(error.safe_summary().contains("child limit"), "{error:?}");
}
