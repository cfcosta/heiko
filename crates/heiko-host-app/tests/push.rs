//! Sending work to GitHub (ADR 0023, 0077): a chat's pull request
//! carries only the chat's commits, replayed onto GitHub's `main`, and
//! local `main` is never pushed. GitHub is a bare repository
//! reached through a `file://` URL, and the forge a fake that opens the
//! pull requests and answers their checks.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::path::Path;

use heiko_agent::tool::RunId;
use heiko_testing::{git::git, scripted::ScriptedModel};
use heiko_ui::host::Host;
use heiko_ui_state::models::ModelChoice;

use crate::common::{
    self,
    forge::{FakeForge, bare_branch, bare_has, make_bare},
    host::{finish_run, host_in_memory, resume_and_finish},
};

/// A host signed in to GitHub, reaching it at `github` through `forge`,
/// on `llm`, with nothing cloned yet.
fn host(
    llm: ScriptedModel,
    forge: std::sync::Arc<FakeForge>,
    data: &Path,
) -> (Host, heiko_ui::host::HostWiring) {
    let (host, events) = host_in_memory(data, llm);
    (host.with_forge(forge), events)
}

/// Runs `run` on `prompt` to its end, as a message to it does.
fn go_on(
    host: &Host,
    events: &mut heiko_ui::host::HostWiring,
    run: &RunId,
    prompt: &str,
) {
    resume_and_finish(host, events, run, prompt);
}

fn write(path: &str, text: &str) -> serde_json::Value {
    serde_json::json!({ "path": path, "content": text })
}

/// The repository as the sidebar lists it.
fn listed(host: &Host, name: &str) -> heiko_ui_state::catalog::Repo {
    host.block_on(host.catalog()).repo(name).unwrap().clone()
}

/// Two independent checkouts can have open changes at the same time.
/// Finishing one leaves the other PR and its branch untouched.
#[test]
fn one_issue_and_one_change_are_independent_of_a_second_open_pr() {
    use heiko_ui_plugin::forge::MergeMethod;
    use heiko_ui_state::view::Ending;

    let remote_root = tempfile::tempdir().unwrap();
    let api_bare =
        make_bare(remote_root.path(), "cfcosta/api", "api.txt", "v0\n");
    let web_bare =
        make_bare(remote_root.path(), "cfcosta/web", "web.txt", "v0\n");

    let web_url = format!("file://{}", remote_root.path().display());
    let forge =
        std::sync::Arc::new(FakeForge::at(web_url).signed_in("cfcosta"));

    let commit = |message: &str| {
        crate::common::script_call(
            "vcs_commit",
            &serde_json::json!({ "message": message }),
        )
    };
    let llm = ScriptedModel::new()
        .turn(|t| {
            t.tool_call(
                "codemode",
                crate::common::script_call(
                    "issue_open",
                    &serde_json::json!({ "title": "Ship API auth" }),
                ),
            )
        })
        .turn(|t| {
            t.tool_call(
                "codemode",
                crate::common::script_call(
                    "issue_link_github",
                    &serde_json::json!({
                        "repo": "cfcosta/api",
                        "number": 19,
                        "title": "Auth token race"
                    }),
                ),
            )
        })
        .turn(|t| t.tool_call("write", write("auth.rs", "pub fn auth() {}\n")))
        .turn(|t| t.tool_call("codemode", commit("feat(api): add auth")))
        .turn(|t| t.text("Implemented auth."))
        .turn(|t| {
            t.tool_call("write", write("login.ts", "export const login = 1;\n"))
        })
        .turn(|t| t.tool_call("codemode", commit("feat(web): add login")))
        .turn(|t| t.text("Implemented login."))
        // Follow-up turn while In review:
        .turn(|t| {
            t.tool_call("write", write("refresh.rs", "pub fn refresh() {}\n"))
        })
        .turn(|t| t.tool_call("codemode", commit("fix(api): refresh token")))
        .turn(|t| t.text("Added token refresh."));

    let data = tempfile::tempdir().unwrap();
    let (host, mut events) = host(llm, forge.clone(), data.path());
    let api_repo = host.block_on(host.clone_from_forge("cfcosta/api")).unwrap();
    let web_repo = host.block_on(host.clone_from_forge("cfcosta/web")).unwrap();
    let api_checkout = common::checkout(&host, &api_repo.name);
    let web_checkout = common::checkout(&host, &web_repo.name);
    let api_main_0 = api_checkout.blocking().trunk().unwrap();
    let web_main_0 = web_checkout.blocking().trunk().unwrap();
    let agent = host
        .block_on(host.plugin_act(
            heiko_agents::NAME,
            serde_json::json!({
                "act":"create", "name":"api", "purpose":"Implement API issues"
            }),
        ))
        .unwrap()
        .unwrap();
    let owner = serde_json::from_value(agent["id"].clone()).unwrap();
    let run = host
        .block_on(host.start_as(
            "Ship API auth",
            &ModelChoice::default(),
            owner,
            Some(&api_repo.id),
            None,
        ))
        .unwrap();
    assert_eq!(run.owner, owner.scope());
    finish_run(&host, &mut events, &run.id);

    let issue_before =
        host.block_on(host.issue_head_of(&run.id)).unwrap().unwrap();
    // A change acquired by an agent contributes to the agent's
    // tracker. A personal session in the same clone cannot claim it.
    assert!(
        host.block_on(host.start_on(
            "not mine",
            &ModelChoice::default(),
            &api_repo.name,
            Some(issue_before.id.clone().try_into().unwrap())
        ))
        .is_err()
    );
    assert_eq!(issue_before.column, "in_progress");
    assert_eq!(issue_before.github_issues.len(), 1);
    assert_eq!(issue_before.github_issues[0].number, 19);

    use heiko_ui_state::pull_request::Publish;
    let api = host.block_on(host.prepare_review(&run.id)).unwrap();
    let draft = api.proposal().unwrap();
    assert_eq!(draft.repo.as_str(), "cfcosta/api");
    assert!(!draft.keep_pushing, "named sessions require a fresh review");
    assert!(
        draft.body.contains("Closes cfcosta/api#19"),
        "{}",
        draft.body
    );
    let Some(Publish::Open(mut edits)) = api.publish() else {
        panic!("expected draft")
    };
    edits.draft = false;
    edits.keep_pushing = true;
    edits.reviewers = vec!["reviewer1".into()];
    let shipped = host
        .block_on(host.publish(&run.id, Publish::Open(edits)))
        .unwrap();
    assert!(shipped.pull().is_some());
    let web = host
        .block_on(host.start(
            "Ship login",
            &ModelChoice::default(),
            &web_repo.name,
        ))
        .unwrap();
    finish_run(&host, &mut events, &web.id);
    let web_review = host.block_on(host.prepare_review(&web.id)).unwrap();
    let web_draft = web_review.proposal().unwrap();
    assert_eq!(web_draft.repo.as_str(), "cfcosta/web");
    assert!(web_draft.keep_pushing, "personal keeps the draft default");
    let Some(Publish::Open(mut edits)) = web_review.publish() else {
        panic!("expected draft")
    };
    edits.draft = false;
    edits.keep_pushing = false;
    host.block_on(host.publish(&web.id, Publish::Open(edits)))
        .unwrap();
    let web_head = bare_branch(&web_bare, &web_draft.branch);
    assert!(bare_has(&web_bare, &web_head, "login.ts"));
    assert!(!bare_has(&web_bare, &web_head, "auth.rs"));
    let pulls = forge.pulls();
    assert_eq!(pulls.len(), 2);
    assert!(pulls[0].body.contains("Closes cfcosta/api#19"));
    assert!(!pulls[1].body.contains("cfcosta/api"));
    assert_eq!(listed(&host, &api_repo.name).open_prs, 1);
    assert_eq!(listed(&host, &web_repo.name).open_prs, 1);
    let issue_in_review =
        host.block_on(host.issue_head_of(&run.id)).unwrap().unwrap();
    assert_eq!(issue_in_review.column, "in_review");
    assert_eq!(issue_in_review.prs.len(), 1);

    // Run stays resumable (`In review`)! Follow-up turn pushes to api's PR branch.
    assert_eq!(host.block_on(host.ending_of(&run.id)).unwrap(), None);
    go_on(&host, &mut events, &run.id, "add token refresh");
    assert!(host.block_on(host.push_later_commits(&run.id)).unwrap());
    let api_pr_head = bare_branch(&api_bare, &draft.branch);
    assert!(bare_has(&api_bare, &api_pr_head, "refresh.rs"));

    assert!(bare_has(&api_bare, &api_pr_head, "auth.rs"));
    assert!(!bare_has(&api_bare, &api_pr_head, "login.ts"));
    assert_eq!(api_checkout.blocking().trunk().unwrap(), api_main_0);
    assert_eq!(web_checkout.blocking().trunk().unwrap(), web_main_0);
    let target = host.review(&run.id).unwrap().pull().unwrap().target();
    let merged = host
        .block_on(host.merge_pull_request(
            &run.id,
            &target,
            MergeMethod::Squash,
        ))
        .unwrap();
    assert_eq!(merged.ending(), Some(Ending::Merged));
    assert_eq!(
        host.block_on(host.ending_of(&run.id)).unwrap(),
        Some(Ending::Merged)
    );
    assert_eq!(listed(&host, &api_repo.name).open_prs, 0);
    assert_eq!(listed(&host, &web_repo.name).open_prs, 1);
    assert_eq!(host.block_on(host.ending_of(&web.id)).unwrap(), None);
    assert_eq!(bare_branch(&web_bare, &web_draft.branch), web_head);
    assert_eq!(web_checkout.blocking().trunk().unwrap(), web_main_0);
    assert_eq!(
        api_checkout.blocking().trunk().unwrap(),
        git(&api_bare, &["rev-parse", "refs/heads/main"])
    );
    let issue_done =
        host.block_on(host.issue_head_of(&run.id)).unwrap().unwrap();
    assert_eq!(issue_done.column, "done");
    assert_eq!(issue_done.prs.len(), 1);
    assert!(issue_done.prs.iter().all(|pr| matches!(
        pr.state,
        heiko_ui_plugin::points::IssuePrState::Merged
    )));
}
