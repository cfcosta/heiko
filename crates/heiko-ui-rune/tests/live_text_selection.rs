use hegel::{TestCase, generators as gs};
use heiko_agent::tool::RunId;
use heiko_ui_rune::{RuneShellState, handle_key, view};
use heiko_ui_state::{
    route::Route,
    update::HostUpdate,
    view::{Item, RunView},
    workspace::headless::HeadlessWorkspace,
};
use rune::{ElementInfo, Env, Key, KeyEvent, Mods, Runtime};

fn chat(width: f32, paragraphs: &[&str]) -> Runtime<RuneShellState> {
    let mut workspace =
        HeadlessWorkspace::new(heiko_crdt::dot::ReplicaId::from_bytes([7; 16]));
    let id = RunId("selection-test".into());
    let mut run = RunView::new(id.clone(), "Selection test", "coder", "test");
    run.items = vec![Item::Text(paragraphs.join("\n\n"))];
    workspace.apply(&HostUpdate::Run(Box::new(run)), 1);
    workspace.navigate(Route::Run(id));
    let viewport = (width, 900.0);
    let mut state = RuneShellState::from_workspace(workspace, width);
    state.window_size = viewport;
    let mut runtime = Runtime::new(state, view, viewport, Env::new(true, 1.0));
    heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
    runtime.on_key = Some(handle_key);
    runtime.frame(0.0);
    runtime.settle_all();
    runtime.frame(1.0 / 60.0);
    runtime
}

fn text_ends(element: &ElementInfo) -> [(f32, f32); 2] {
    let [x, y, _, _] = element.rect;
    let [left, top, _, _] = element.inset;
    let [width, height] = element.text_size.expect("laid out paragraph");
    let [visible_x, visible_y, visible_width, visible_height] = element.visible;
    assert!(width > 2.0 && height > 0.0);
    let start = (x + left + 0.5, y + top + height / 2.0);
    let end = (start.0 + width - 1.0, start.1);
    for (px, py) in [start, end] {
        assert!((visible_x..visible_x + visible_width).contains(&px));
        assert!((visible_y..visible_y + visible_height).contains(&py));
    }
    [start, end]
}

fn click_at(runtime: &mut Runtime<RuneShellState>, point: (f32, f32)) {
    runtime.pointer_move(point.0, point.1);
    runtime.pointer_down(point.0, point.1);
    runtime.pointer_up(point.0, point.1);
    runtime.frame(0.0);
}

fn copy(runtime: &mut Runtime<RuneShellState>) {
    runtime.key(KeyEvent {
        key: Key::Command('c'),
        mods: Mods {
            cmd: true,
            ..Mods::default()
        },
    });
    runtime.frame(0.0);
}

fn paragraph(runtime: &Runtime<RuneShellState>, text: &str) -> ElementInfo {
    runtime
        .elements()
        .into_iter()
        .find(|element| element.text.as_deref() == Some(text))
        .unwrap_or_else(|| panic!("missing paragraph {text:?}"))
}

#[hegel::test(test_cases = 72)]
fn live_text_selection_copies_the_generated_graphemes_from_the_selected_paragraph(
    tc: TestCase,
) {
    let pieces = tc.draw(
        gs::vecs(gs::sampled_from(vec![
            "a",
            "é",
            "e\u{301}",
            "🦀",
            "👩‍💻",
            "並",
        ]))
        .min_size(2)
        .max_size(5),
    );
    let expected = pieces.join("");
    let width = tc.draw(gs::sampled_from(vec![390.0, 690.0, 1440.0]));
    let before = tc.draw(gs::booleans());
    let backward = tc.draw(gs::booleans());
    let rerender_during_drag = tc.draw(gs::booleans());
    let target = usize::from(tc.draw(gs::booleans()));
    let blocks = if before {
        ["", &expected, "", &expected, ""]
    } else {
        [&*expected, "", &expected, "", ""]
    };
    let mut runtime = chat(width, &blocks);
    let clipboard = rune::clipboard::memory();
    runtime.use_clipboard(&clipboard);
    clipboard.set_text("clipboard sentinel");

    let elements = runtime.elements();
    let duplicates: Vec<_> = elements
        .iter()
        .filter(|element| element.text.as_deref() == Some(expected.as_str()))
        .collect();
    assert_eq!(duplicates.len(), 2);
    assert_ne!(duplicates[0].path, duplicates[1].path);
    let [start, end] = text_ends(duplicates[target]);
    let (from, to) = if backward { (end, start) } else { (start, end) };
    runtime.pointer_move(from.0, from.1);
    runtime.pointer_down(from.0, from.1);
    if rerender_during_drag {
        runtime.invalidate();
    }
    runtime.frame(0.0);
    runtime.pointer_move(to.0, to.1);
    runtime.frame(0.0);
    runtime.pointer_up(to.0, to.1);
    runtime.invalidate();
    runtime.frame(0.0);

    let selection = runtime.selection().expect("a nonempty Rune selection");
    assert_eq!(selection.backward(), backward);
    let selected: Vec<_> = selection
        .texts()
        .iter()
        .filter(|text| text.is_selected())
        .collect();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].path(), duplicates[target].path);
    assert_eq!(selected[0].range(), 0..expected.len());
    assert_eq!(selected[0].text(), expected);
    let visible_selection: Vec<_> = runtime
        .elements()
        .into_iter()
        .filter(|element| element.selected.is_some())
        .collect();
    assert_eq!(visible_selection.len(), 1);
    assert_eq!(visible_selection[0].path, duplicates[target].path);
    assert_eq!(
        visible_selection[0].selected.as_deref(),
        Some(expected.as_str())
    );

    copy(&mut runtime);
    assert_eq!(
        clipboard.content().unwrap().text().as_bytes(),
        expected.as_bytes()
    );
}

#[test]
fn live_text_selection_empty_transcript_leaves_clipboard_unchanged() {
    let mut runtime = chat(390.0, &["", "", ""]);
    let clipboard = rune::clipboard::memory();
    runtime.use_clipboard(&clipboard);
    clipboard.set_text("clipboard sentinel");
    click_at(&mut runtime, (5.0, 420.0));
    assert!(runtime.selection().is_none());
    copy(&mut runtime);
    assert_eq!(clipboard.content().unwrap().text(), "clipboard sentinel");
}

#[test]
fn live_text_selection_clicks_choose_a_unicode_word_and_then_a_paragraph() {
    let word = "cafe\u{301}";
    let line = "cafe\u{301} 🦀";
    for width in [390.0, 1440.0] {
        let mut runtime = chat(width, &[line]);
        let clipboard = rune::clipboard::memory();
        runtime.use_clipboard(&clipboard);
        let [start, _] = text_ends(&paragraph(&runtime, line));
        let first_word = (start.0 + 8.0, start.1);
        click_at(&mut runtime, first_word);
        assert!(runtime.selection().is_none());
        click_at(&mut runtime, first_word);
        let word_selection = runtime.selection().expect("double-click word");
        assert_eq!(word_selection.texts()[0].range(), 0..word.len());
        copy(&mut runtime);
        assert_eq!(
            clipboard.content().unwrap().text().as_bytes(),
            word.as_bytes()
        );

        click_at(&mut runtime, first_word);
        let line_selection =
            runtime.selection().expect("triple-click paragraph");
        assert_eq!(line_selection.texts()[0].range(), 0..line.len());
        copy(&mut runtime);
        assert_eq!(
            clipboard.content().unwrap().text().as_bytes(),
            line.as_bytes()
        );

        click_at(&mut runtime, (5.0, 420.0));
        assert!(runtime.selection().is_none());
    }
}

#[test]
fn live_text_selection_transcript_paragraphs_have_separate_ranges() {
    // The old Document selected across every registered text. The live chat
    // renderer gives each paragraph its own selection scope.
    let first = "first";
    let second = "second";
    let mut runtime = chat(1440.0, &[first, second]);
    let [start, _] = text_ends(&paragraph(&runtime, first));
    let [_, end] = text_ends(&paragraph(&runtime, second));
    runtime.pointer_move(start.0, start.1);
    runtime.pointer_down(start.0, start.1);
    runtime.frame(0.0);
    runtime.pointer_move(end.0, end.1);
    runtime.frame(0.0);
    runtime.pointer_up(end.0, end.1);
    runtime.frame(0.0);
    assert!(paragraph(&runtime, second).selected.is_none());
    if let Some(selection) = runtime.selection() {
        assert!(
            selection
                .texts()
                .iter()
                .all(|text| text.path() == paragraph(&runtime, first).path)
        );
    }
}

#[test]
fn live_text_selection_survives_clipping_and_clears_when_the_chat_unmounts() {
    let expected = "A selected café 🦀";
    let mut blocks = vec!["Fill the transcript."; 42];
    blocks.push(expected);
    let mut runtime = chat(1440.0, &blocks);
    let clipboard = rune::clipboard::memory();
    runtime.use_clipboard(&clipboard);
    let element = paragraph(&runtime, expected);
    let [start, end] = text_ends(&element);
    runtime.pointer_move(start.0, start.1);
    runtime.pointer_down(start.0, start.1);
    runtime.frame(0.0);
    runtime.pointer_move(end.0, end.1);
    runtime.frame(0.0);
    runtime.pointer_up(end.0, end.1);
    runtime.frame(0.0);
    assert_eq!(runtime.selected_text().as_deref(), Some(expected));

    // The live chat scroller clips its paragraphs. They remain mounted and
    // copyable even when the viewport hides the selection.
    assert_eq!(
        runtime.scroll_at_bottom("run-transcript-scroll"),
        Some(true)
    );
    runtime.update(|_, tx| tx.scroll_to_y("run-transcript-scroll", 0.0));
    runtime.frame(1.0 / 60.0);
    assert_eq!(
        runtime.scroll_at_bottom("run-transcript-scroll"),
        Some(false)
    );
    let clipped = paragraph(&runtime, expected);
    assert_eq!(clipped.path, element.path);
    assert_eq!(clipped.visible[3], 0.0);
    assert_eq!(runtime.selected_text().as_deref(), Some(expected));
    copy(&mut runtime);
    assert_eq!(clipboard.content().unwrap().text(), expected);

    runtime.state.navigate_workspace(Route::History);
    runtime.invalidate();
    runtime.frame(0.0);
    assert!(runtime.selection().is_none());
    runtime
        .state
        .navigate_workspace(Route::Run(RunId("selection-test".into())));
    runtime.invalidate();
    runtime.frame(0.0);
    assert!(paragraph(&runtime, expected).selected.is_none());
    assert!(runtime.selection().is_none());
}
