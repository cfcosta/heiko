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
        let writer = TraceWriter::new(dir.path().to_owned());
        writer.write(trace, &base).await.unwrap();
        let path = dir.path().join(format!("{trace}.md"));
        let first = tokio::fs::read_to_string(&path).await.unwrap();
        assert_eq!(
            first,
            "# Inference trace\n\n### User\n> hello\n> ## Exchange 17\n"
        );
        tokio::fs::remove_file(&path).await.unwrap();
        tokio::fs::create_dir(&path).await.unwrap();
        assert!(writer.write(trace, &base).await.is_err());
    });
}

#[hegel::test(test_cases = 200)]
fn pruning_keeps_exactly_the_unselected_exchanges_and_the_editing_batch(
    tc: TestCase,
) {
    let before = tc.draw(transcript());
    let batch = tc.draw(transcript());
    let stored = Transcript::replay(
        before.iter().cloned().map(heiko_store::Entry::Message),
    )
    .unwrap();
    let positions = stored.positions();
    let view = View::render(&stored, Some(positions.ids()[0]));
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
    let history = Transcript::replay(
        history.into_iter().map(heiko_store::Entry::Message),
    )
    .unwrap();
    assert_eq!(
        rollback_range(&history),
        (end > start + 1).then_some(start..end)
    );
}

#[test]
fn trace_pages_have_no_holes_at_utf8_boundaries() {
    heiko_testing::block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let writer = TraceWriter::new(dir.path().to_owned());
        let id = uuid::Uuid::now_v7();
        let path = dir.path().join(format!("{id}.md"));
        let first = "x".repeat(super::traces::PAGE - 1);
        let last = "📚 fin";
        tokio::fs::write(&path, format!("{first}{last}"))
            .await
            .unwrap();
        let (text, next) = writer.read(id, 0).await.unwrap();
        assert_eq!(text, first);
        assert_eq!(next, Some(first.len()));
        assert_eq!(
            writer.read(id, next.unwrap()).await.unwrap(),
            (last.into(), None)
        );
        assert!(writer.read(id, first.len() + 1).await.is_err());
        assert!(writer.read(id, usize::MAX).await.is_err());
    });
}
