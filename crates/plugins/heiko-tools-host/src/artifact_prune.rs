//! Home-repository resolution for persisted run artifacts (`heiko_tools_host::half`).

use heiko_ui_plugin::{HostRecord, IssueRecord, RepoId};

/// Why a run's `HOST_RECORD` bodies name no one home ([`home_of`]).
#[derive(Debug)]
pub(crate) enum NoHome {
    /// The run has no record.
    Missing,
    /// Its first record is not a [`HostRecord`].
    Malformed(serde_json::Error),
    /// Its records name no home, or more than one.
    Ambiguous,
}

/// The repository a run's artifacts are kept in: its home, the first
/// repository of its first `HOST_RECORD` body. `bodies` are all of them,
/// oldest first. A later one says where else the run works or records a
/// later start in the same home; any other makes the home ambiguous. The
/// run's issue ([`IssueRecord`]) says nothing of where it works, wherever
/// it is among them.
pub(crate) fn home_of<'a>(
    bodies: impl IntoIterator<Item = &'a str>,
) -> Result<RepoId, NoHome> {
    let mut bodies = bodies
        .into_iter()
        .filter(|body| IssueRecord::of(body).is_none());
    let start: HostRecord =
        serde_json::from_str(bodies.next().ok_or(NoHome::Missing)?)
            .map_err(NoHome::Malformed)?;
    let home = start
        .repos
        .into_iter()
        .next()
        .filter(|home| !home.0.is_empty())
        .ok_or(NoHome::Ambiguous)?;
    for body in bodies {
        match serde_json::from_str::<HostRecord>(body) {
            Ok(later) if later.repos.first() == Some(&home) => {}
            _ => return Err(NoHome::Ambiguous),
        }
    }
    Ok(home)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_of_resolves_unique_home_and_ignores_issue_records() {
        let issue = r#"{"issue":"ISS-1"}"#;
        let first = r#"{"project":"p","repos":["alpha","beta"]}"#;
        let resumed = r#"{"project":"p","repos":["alpha"]}"#;
        assert_eq!(
            home_of([issue, first, resumed]).expect("resolved"),
            RepoId("alpha".into())
        );
        assert!(matches!(home_of(std::iter::empty()), Err(NoHome::Missing)));
        assert!(matches!(home_of(["not-json"]), Err(NoHome::Malformed(_))));
        assert!(matches!(
            home_of([r#"{"project":"p","repos":[]}"#]),
            Err(NoHome::Ambiguous)
        ));
        assert!(matches!(
            home_of([first, r#"{"project":"p","repos":["beta"]}"#]),
            Err(NoHome::Ambiguous)
        ));
    }
}
