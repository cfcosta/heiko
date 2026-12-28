//! A session records one owner and at most one local issue link.

use crate::{
    HostEntry,
    HostRecord,
    IssueLink,
    ProjectId,
    RepoId,
    SessionOrigin,
    SessionOwner,
    SessionPlan,
};

fn replay(entries: &[HostEntry]) -> Option<HostRecord> {
    let bodies: Vec<_> = entries
        .iter()
        .map(|entry| serde_json::to_string(entry).unwrap())
        .collect();
    HostRecord::of(bodies.iter().map(String::as_str))
}

#[test]
fn a_session_opens_once_and_has_at_most_one_issue() {
    let bare = HostEntry::Session(SessionOrigin {
        owner: SessionOwner::Local(ProjectId("a".into())),
        checkout: Some(RepoId("repo".into())),
    });
    let named = |issue: &str| HostEntry::Assigned {
        issue: issue.to_owned().try_into().unwrap(),
    };
    let assigned = named("is-1");
    let empty = replay(std::slice::from_ref(&bare)).unwrap();
    assert_eq!(empty.plan, None);
    assert_eq!(empty.issue, None);
    assert_eq!(replay(&[assigned.clone(), bare.clone()]), None);
    assert_eq!(replay(&[bare.clone(), bare.clone()]), None);
    assert_eq!(
        replay(&[bare.clone(), assigned.clone(), named("is-2")]),
        None
    );
    assert_eq!(
        replay(&[bare, assigned.clone(), assigned])
            .unwrap()
            .issue
            .as_ref()
            .map(|issue| issue.as_str()),
        Some("is-1")
    );
    for invalid in [
        r#"{"kind":"assigned","issue":" "}"#,
        r#"{"kind":"assigned","issue":" a"}"#,
        r#"{"kind":"assigned","issue":"a "}"#,
        r#"{"kind":"session","issue":"is-1"}"#,
        r#"{"kind":"activated","workspace":"dir"}"#,
        r#"{"kind":"assigned","owner":null,"issue":"is-1"}"#,
    ] {
        assert!(serde_json::from_str::<HostEntry>(invalid).is_err());
    }
}

#[test]
fn activations_cannot_move_a_session_or_reassign_the_issue() {
    let origin = SessionOrigin {
        owner: SessionOwner::Local(ProjectId("a".into())),
        checkout: Some(RepoId("repo".into())),
    };
    let start = HostEntry::Session(origin.clone());
    let wire = serde_json::to_string(&start).unwrap();
    assert_eq!(
        HostRecord::of([wire
            .replace(r#""checkout":"repo""#, r#""repos":["repo","other"]"#)
            .as_str()]),
        None
    );
    let plan = |m: &str| SessionPlan {
        choice: crate::choice::ModelChoice::new(m, crate::choice::Effort::Auto),
        window: Some(10),
        access: "a".into(),
        workspace: "here".into(),
    };
    let second = HostEntry::Activated(plan("new"));
    let mut changed = serde_json::to_value(&second).unwrap();
    changed["checkout"] = "other".into();
    assert!(serde_json::from_value::<HostEntry>(changed).is_err());
    let history = replay(&[
        start,
        HostEntry::Activated(plan("first")),
        HostEntry::Assigned {
            issue: "one".to_string().try_into().unwrap(),
        },
        second,
    ])
    .unwrap();
    assert_eq!(
        history,
        HostRecord {
            origin,
            plan: Some(plan("new")),
            issue: Some("one".to_string().try_into().unwrap())
        }
    );
}

#[test]
fn the_same_tracker_link_can_only_announce_the_same_id() {
    let link = IssueLink::default();
    let id = |s: &str| s.to_owned().try_into().unwrap();
    let copy = link.clone();
    link.attach(id("a")).unwrap();
    copy.attach(id("a")).unwrap();
    assert!(copy.attach(id("b")).is_err());
    assert_eq!(link.assignment(), Some(&id("a")));
}
