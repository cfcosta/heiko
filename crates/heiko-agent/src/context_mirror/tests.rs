use hegel::{TestCase, generators as gs};
use heiko_ai::message::UserMessage;
use heiko_testing::generators::transcript;

use super::{
    edit::{Action, Request},
    *,
};

#[test]
fn recursive_mirrors_report_only_written_trace_paths() {
    heiko_testing::block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let trace = uuid::Uuid::now_v7();
        let base = [Message::User(UserMessage {
            content: UserContent::Text("hello\n## Exchange 17".into()),
            timestamp: 1,
        })];
        let relative =
            write_crew_mirror(dir.path(), trace, &base).await.unwrap();
        let path = dir.path().join(&relative);
        assert_eq!(relative, format!(".heiko/crew/{trace}/context.md"));
        let first = tokio::fs::read_to_string(&path).await.unwrap();
        assert_eq!(
            first,
            "# Inference trace\n\n### User\n> hello\n> ## Exchange 17\n"
        );
        tokio::fs::remove_file(&path).await.unwrap();
        tokio::fs::create_dir(&path).await.unwrap();
        assert!(write_crew_mirror(dir.path(), trace, &base).await.is_err());
    });
}

#[hegel::test(test_cases = 200)]
fn pruning_keeps_exactly_the_unselected_exchanges_and_the_editing_batch(
    tc: TestCase,
) {
    let before = tc.draw(transcript());
    let batch = tc.draw(transcript());
    let mut positions = Positions::default();
    positions.append(before.len());
    let view =
        View::render(&before, &positions, Some(positions.ids()[0])).unwrap();
    let mut ids = Vec::new();
    let mut expected = Vec::new();
    let mut keep = true;
    for (i, m) in before.iter().enumerate() {
        if !matches!(m, Message::ToolResult(_)) {
            keep = i == 0 || tc.draw(gs::booleans());
            if !keep {
                ids.push(positions.ids()[i]);
            }
        }
        if keep {
            expected.push(m);
        }
    }
    let empty = ids.is_empty();
    let edit = view.compile(
        Request::Prune {
            ids,
            revision: positions.revision(),
        },
        0,
    );
    if empty {
        assert!(edit.is_err());
        return;
    }
    let Action::Queue(edit) = edit.unwrap() else {
        panic!("expected edit")
    };
    let rewrite = edit.finish(before.len() + batch.len());
    expected.extend(&batch);
    let actual = heiko_store::project(
        &rewrite.slots,
        before.iter().chain(&batch),
        |_| panic!("unexpected insertion"),
    )
    .unwrap();
    assert_eq!(actual, expected);
}

#[hegel::test(test_cases = 200)]
fn rollback_targets_only_the_last_assistant_batch_and_keeps_steering(
    tc: TestCase,
) {
    let mut history = tc.draw(transcript());
    let end = history.len();
    let start = history
        .iter()
        .rposition(|m| matches!(m, Message::Assistant(_)))
        .unwrap();
    history.push(history[0].clone());
    assert_eq!(
        rollback_range(&history),
        (end > start + 1).then_some(start..end)
    );
}
