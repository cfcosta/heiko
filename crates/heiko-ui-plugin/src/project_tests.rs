//! A session records one owner and at most one local issue link.

use crate::{HostEntry, HostRecord, IssueLink, ProjectId, RepoId};

#[test]
fn session_history_has_one_owner_and_one_assignment() {
    let start = |project: &str, issue: Option<&str>| {
        serde_json::to_string(&HostEntry::Session(HostRecord {
            checkout: Some(RepoId("repo".into())),
            issue: issue.map(str::to_owned),
            ..HostRecord::new(crate::SessionOwner::Local(ProjectId(
                project.to_owned(),
            )))
        }))
        .unwrap()
    };
    let named = |issue: &str| {
        serde_json::to_string(&HostEntry::Assigned {
            issue: issue.to_owned(),
        })
        .unwrap()
    };
    let of = |bodies: &[&String]| {
        HostRecord::of(bodies.iter().map(|body| body.as_str()))
    };
    let bare = start("a", None);
    assert_eq!(of(&[&bare, &bare.replace("repo", "other")]), None);
    assert_eq!(
        of(&[&bare
            .replace(r#""checkout":"repo""#, r#""repos":["repo","other"]"#)]),
        None
    );
    let assigned = named("is-1");
    let explicit = start("a", Some("is-1"));
    assert_eq!(of(&[&bare]).unwrap().issue, None);
    assert_eq!(of(&[&start("a", Some(" "))]), None);
    assert_eq!(
        of(&[&bare, &assigned, &explicit]).unwrap().issue.as_deref(),
        Some("is-1")
    );
    assert_eq!(of(&[&assigned, &bare]), None);
    assert_eq!(of(&[&bare, &start("b", None)]), None);
    assert_eq!(of(&[&explicit, &named("is-2")]), None);
    assert_eq!(
        of(&[&bare, &r#"{"kind":"session","issue":"is-1"}"#.to_string()]),
        None
    );
}

#[test]
fn the_same_tracker_link_can_only_announce_the_same_id() {
    let link = IssueLink::default();
    assert!(link.attach("  ").is_err());
    let copy = link.clone();
    link.attach("a").unwrap();
    copy.attach("a").unwrap();
    assert!(copy.attach("b").is_err());
    assert_eq!(link.assignment(), Some("a"));
}
