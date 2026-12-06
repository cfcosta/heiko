//! Issues, as core knows them (ADR 0075): an id on a run, and for the
//! rest the book of the plugin that keeps the project's
//! ([`points::ISSUES`]). With no book every screen draws without
//! issues: a run shows its own title and one chat.

use gpui::{Context, Focusable as _, Window};
use heiko_agent::tool::RunId;
use heiko_ui_plugin::{
    ProjectId,
    points::{self, IssueBook, IssueHead, MoveAnswer, ProposedMove},
};

use super::Workspace;
use crate::{
    route::Route,
    view::{Origin, RunView},
};

/// A project's issues, with the plugin that keeps them.
pub type KeptBook = (&'static str, IssueBook);

/// Whether the board and the list show `issue` while `filters` are
/// pressed: an issue gated by `shown_by` stays hidden unless that
/// filter is pressed, and every pressed filter must either be its
/// `shown_by` gate or appear in its `tags`.
pub fn shows(
    issue: &IssueHead,
    filters: &std::collections::BTreeSet<String>,
) -> bool {
    if let Some(by) = &issue.shown_by
        && !filters.contains(by.as_str())
    {
        return false;
    }
    filters.iter().all(|filter| {
        issue.shown_by.as_deref() == Some(filter.as_str())
            || issue.tags.iter().any(|tag| tag == filter)
    })
}

/// When an issue was made, as its page says it: `Today 04:31`,
/// `Yesterday 22:10`, `Sep 26 19:02`. Both are seconds since the epoch;
/// the day is UTC's.
pub fn created_label(created: i64, now: i64) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct",
        "Nov", "Dec",
    ];
    const DAY: i64 = 86_400;
    let (day, second) = (created.div_euclid(DAY), created.rem_euclid(DAY));
    let clock = format!("{:02}:{:02}", second / 3600, second % 3600 / 60);
    match now.div_euclid(DAY) - day {
        0 => format!("Today {clock}"),
        1 => format!("Yesterday {clock}"),
        _ => {
            // The civil date of a day count, as Howard Hinnant's
            // `civil_from_days` works it out.
            let z = day + 719_468;
            let doe = z.rem_euclid(146_097);
            let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let date = doy - (153 * mp + 2) / 5 + 1;
            let month = if mp < 10 { mp + 3 } else { mp - 9 };
            format!("{} {date} {clock}", MONTHS[(month - 1) as usize])
        }
    }
}

/// Parses a GitHub issue reference (`owner/repo#42`, `#42`, `42`, or a
/// full `https://github.com/owner/repo/issues/42` URL) into `(repo, number)`.
pub fn parse_github_issue_ref(
    text: &str,
    default_repo: Option<&str>,
) -> Option<(String, u64)> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed
        .strip_prefix("https://github.com/")
        .or_else(|| trimmed.strip_prefix("http://github.com/"))
    {
        let mut parts = rest.split('/').filter(|s| !s.is_empty());
        let owner = parts.next()?;
        let name = parts.next()?;
        let kind = parts.next()?;
        if kind != "issues" {
            return None;
        }
        let num_str = parts.next()?.split(['?', '#']).next()?;
        let number = num_str.parse::<u64>().ok().filter(|n| *n > 0)?;
        return Some((format!("{owner}/{name}"), number));
    }
    if let Some((repo, num_str)) = trimmed.split_once('#') {
        let number = num_str.trim().parse::<u64>().ok().filter(|n| *n > 0)?;
        let repo = if repo.trim().is_empty() {
            default_repo?.to_owned()
        } else {
            let repo = repo.trim();
            if !repo.contains('/') {
                return None;
            }
            repo.to_owned()
        };
        return Some((repo, number));
    }
    let number = trimmed.parse::<u64>().ok().filter(|n| *n > 0)?;
    Some((default_repo?.to_owned(), number))
}

impl Workspace {
    /// The issues of `project`, from the first plugin that keeps them.
    /// On a phone it is the book the computer built.
    pub fn issue_book_of(&self, project: &ProjectId) -> Option<KeptBook> {
        self.contributions_by(
            points::ISSUES,
            &points::AtProject::new(project.0.as_str()),
        )
        .into_iter()
        .next()
    }

    /// The open project's issues.
    pub fn issue_book(&self) -> Option<KeptBook> {
        self.issue_book_of(&self.open_project()?)
    }

    /// The book that lists `run`'s issue: its project's, when the run
    /// has an issue and the book knows it.
    pub fn book_of_run(&self, run: &RunView) -> Option<KeptBook> {
        let issue = run.issue.as_deref()?;
        self.issue_book_of(self.project_of(run))
            .filter(|(_, book)| book.issue(issue).is_some())
    }

    /// The runs of `project` that work on `issue`, oldest first: those
    /// whose own record names it, which is core's truth, in the order
    /// `listed` (the book's) gives them, then any it does not list. A
    /// sub-agent is its parent's, and is left out.
    pub fn issue_runs<'a>(
        &'a self,
        project: &ProjectId,
        issue: &str,
        listed: &[RunId],
    ) -> Vec<&'a RunView> {
        let mut runs: Vec<(usize, &RunView)> = self
            .runs
            .iter()
            .rev()
            .filter(|run| {
                run.issue.as_deref() == Some(issue)
                    && !matches!(run.origin, Origin::SubAgent { .. })
                    && self.project_of(run) == project
            })
            .enumerate()
            .map(|(n, run)| {
                let at = listed.iter().position(|id| *id == run.id);
                (at.unwrap_or(listed.len() + n), run)
            })
            .collect();
        runs.sort_by_key(|(at, _)| *at);
        runs.into_iter().map(|(_, run)| run).collect()
    }

    /// The runs of the open project's issue `head`.
    pub fn runs_on<'a>(&'a self, head: &IssueHead) -> Vec<&'a RunView> {
        match self.open_project() {
            Some(project) => self.issue_runs(&project, &head.id, &head.runs),
            None => Vec::new(),
        }
    }

    /// The newest run of the open project's issue with the id `issue`:
    /// the one its page opens on.
    pub fn newest_run_on(&self, issue: &str) -> Option<RunId> {
        let project = self.open_project()?;
        let listed = self
            .issue_book_of(&project)
            .and_then(|(_, book)| {
                book.issue(issue).map(|head| head.runs.clone())
            })
            .unwrap_or_default();
        self.issue_runs(&project, issue, &listed)
            .last()
            .map(|run| run.id.clone())
    }

    /// An issue's page opens on its newest run once it has one, as that
    /// run's own screen: a run has no page of its own (ADR 0075).
    pub(super) fn settle_issue_route(&mut self) {
        let Route::Issue { issue } = &self.route else {
            return;
        };
        if let Some(run) = self.newest_run_on(issue) {
            self.route = Route::Run(run.clone());
            self.current = Some(run);
            self.follow = true;
        }
    }

    /// The moves of `run`'s issue that wait for the person, drawn at
    /// the end of its chat: the ones it proposed, and any whose run is
    /// not said or not here. A move to the column the issue is in
    /// already is no move.
    pub fn moves_at(&self, run: &RunView) -> Vec<(&'static str, ProposedMove)> {
        let Some((plugin, book)) = self.book_of_run(run) else {
            return Vec::new();
        };
        let Some(head) = run.issue.as_deref().and_then(|id| book.issue(id))
        else {
            return Vec::new();
        };
        book.moves_of(&head.id)
            .filter(|proposed| proposed.to != head.column)
            .filter(|proposed| match &proposed.run {
                Some(by) => *by == run.id || self.run(by).is_none(),
                None => true,
            })
            .map(|proposed| (plugin, proposed.clone()))
            .collect()
    }

    /// The person's answer to a proposed move: `plugin` carries out
    /// the answer's action in the open project.
    pub fn answer_move(
        &mut self,
        plugin: &str,
        answer: &MoveAnswer,
        cx: &mut Context<Self>,
    ) {
        // Done says the answer once the move no longer waits.
        let proposed = self.open_project().and_then(|project| {
            let (_, book) = self.issue_book_of(&project)?;
            let proposed = book.moves.iter().find(|proposed| {
                &proposed.confirm == answer || &proposed.refuse == answer
            })?;
            Some((project, format!("move:{}", proposed.id)))
        });
        if let Some((project, id)) = proposed {
            self.answering(
                &project,
                &id,
                crate::inbox::Answer::Said(answer.label.clone()),
                cx,
            );
        }
        self.act_in_project(plugin, &answer.action, &answer.args, cx);
        self.settle_inbox(cx);
    }

    /// Carries out `plugin`'s `action` as a button of its page of the
    /// open project would.
    fn act_in_project(
        &mut self,
        plugin: &str,
        action: &str,
        args: &serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.open_project() else {
            return;
        };
        let origin = crate::plugins::Origin {
            run: None,
            params: [(crate::route::PROJECT_PARAM.to_owned(), project.0)]
                .into(),
        };
        self.plugin_action(plugin, action, args, &origin, cx);
    }

    /// "Save for later": the plugin makes an issue of what is written,
    /// and no run starts. The composer is left empty.
    pub fn save_for_later(&mut self, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).text().trim().to_owned();
        let Some((plugin, save)) = self
            .issue_book()
            .and_then(|(plugin, book)| Some((plugin, book.save?)))
        else {
            return;
        };
        if text.is_empty() {
            return;
        }
        self.clear_composer_draft(cx);
        self.composer.update(cx, |input, cx| input.clear(cx));
        self.act_in_project(
            plugin,
            &save,
            &serde_json::json!({ "text": text }),
            cx,
        );
        cx.notify();
    }

    /// Sets the text in the GitHub issue link input, as if typed.
    pub fn set_github_issue_ref(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = text.to_owned();
        self.github_issue_ref
            .update(cx, |input, cx| input.set_text(text, cx));
    }

    /// Links the typed GitHub issue (`owner/repo#N` or `#N`) onto `issue`
    /// via the issue book's `link_github` action (ADR 0077).
    pub fn link_github_issue(&mut self, issue: &str, cx: &mut Context<Self>) {
        let raw = self.github_issue_ref.read(cx).text().trim().to_owned();
        let Some((plugin, action)) = self
            .issue_book()
            .and_then(|(plugin, book)| Some((plugin, book.link_github?)))
        else {
            return;
        };
        let default_repo = self.open_project().and_then(|project| {
            self.catalog
                .repos_of(&project)
                .into_iter()
                .find_map(|repo| repo.forge.clone())
        });
        let Some((repo, number)) =
            parse_github_issue_ref(&raw, default_repo.as_deref())
        else {
            return;
        };
        let url = format!("https://github.com/{repo}/issues/{number}");
        self.github_issue_ref
            .update(cx, |input, cx| input.clear(cx));
        self.act_in_project(
            plugin,
            &action,
            &serde_json::json!({
                "id": issue,
                "repo": repo,
                "number": number,
                "url": url,
            }),
            cx,
        );
        cx.notify();
    }

    /// Removes a linked GitHub issue (`repo#number`) from `issue`.
    pub fn unlink_github_issue(
        &mut self,
        issue: &str,
        repo: &str,
        number: u64,
        cx: &mut Context<Self>,
    ) {
        let Some((plugin, action)) = self
            .issue_book()
            .and_then(|(plugin, book)| Some((plugin, book.link_github?)))
        else {
            return;
        };
        self.act_in_project(
            plugin,
            &action,
            &serde_json::json!({
                "id": issue,
                "repo": repo,
                "number": number,
                "unlink": true,
            }),
            cx,
        );
        cx.notify();
    }

    /// The issue the new run's sentence names, while the open project's
    /// book still lists it; none is "no issue": the run starts on none.
    pub fn new_run_issue(&self) -> Option<String> {
        let picked = self.new_run_issue.as_deref()?;
        self.issue_book()?
            .1
            .issue(picked)
            .map(|head| head.id.clone())
    }

    /// Names the issue the new run is for; none starts it on none.
    pub fn pick_new_run_issue(
        &mut self,
        issue: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.new_run_issue = issue;
        self.issue_word_open = false;
        cx.notify();
    }

    /// The issue a run started from the composer now works on: the one
    /// whose page is open, or the one the new run's sentence names.
    pub(super) fn start_issue(&self) -> Option<String> {
        match &self.route {
            Route::Issue { issue } => Some(issue.clone()),
            Route::NewRun => self.new_run_issue(),
            _ => None,
        }
    }

    /// Opens the new run's composer with `issue` named in its sentence.
    pub fn new_run_on(
        &mut self,
        issue: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_run_issue = Some(issue.to_owned());
        self.start_new_run(window, cx);
    }

    /// Start, on the page of an issue with no run: a run on the issue,
    /// told what is written, or to work on the issue when nothing is.
    pub fn start_on_issue(&mut self, cx: &mut Context<Self>) {
        let Route::Issue { issue } = &self.route else {
            return;
        };
        let typed = self.composer.read(cx).text().trim().to_owned();
        let text = if typed.is_empty() {
            let title = self
                .issue_book()
                .and_then(|(_, book)| Some(book.issue(issue)?.title.clone()))
                .filter(|title| !title.is_empty());
            match title {
                Some(title) => format!("Work on {issue}: {title}."),
                None => format!("Work on {issue}."),
            }
        } else {
            typed
        };
        self.clear_composer_draft(cx);
        self.composer.update(cx, |input, cx| input.clear(cx));
        self.submit_prompt(text, cx);
    }

    /// Opens the open project's board, from a phone's issue: it starts
    /// the way back anew, as a tab does.
    pub fn open_board(&mut self, cx: &mut Context<Self>) {
        self.switch_tab(crate::route::Tab::Issues, cx);
    }

    /// Opens the page of the issue with the id `issue`.
    pub fn open_issue(&mut self, issue: &str, cx: &mut Context<Self>) {
        self.navigate(Route::issue(issue), cx);
    }

    /// Opens the page of an issue with no run, its composer taking the
    /// keys: "Start a run".
    pub fn start_a_run(
        &mut self,
        issue: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_issue(issue, cx);
        self.composer.read(cx).focus_handle(cx).focus(window, cx);
    }

    /// The time now, in seconds since the epoch.
    pub(crate) fn now_secs(&self) -> i64 {
        (self.now() / 1_000_000_000) as i64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(tags: &[&str], shown_by: Option<&str>) -> IssueHead {
        IssueHead {
            id: "is-1".into(),
            tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
            shown_by: shown_by.map(str::to_owned),
            ..IssueHead::default()
        }
    }

    /// With no filter every issue shows but the ones a filter shows;
    /// filters combine by intersecting tags while unlocking `shown_by`.
    #[test]
    fn filters_combine_tags_and_unlock_what_they_show() {
        let set = |ids: &[&str]| -> std::collections::BTreeSet<String> {
            ids.iter().map(|id| (*id).to_owned()).collect()
        };
        assert!(shows(&issue(&[], None), &set(&[])));
        assert!(shows(&issue(&["bugs"], None), &set(&[])));
        assert!(!shows(&issue(&[], Some("done")), &set(&[])));
        assert!(shows(&issue(&["bugs"], None), &set(&["bugs"])));
        assert!(!shows(&issue(&["p0"], None), &set(&["bugs"])));
        assert!(shows(&issue(&[], Some("done")), &set(&["done"])));
        assert!(!shows(&issue(&["bugs"], Some("done")), &set(&["bugs"])));
        assert!(shows(
            &issue(&["bugs", "done"], Some("done")),
            &set(&["bugs", "done"])
        ));
        assert!(!shows(
            &issue(&["done"], Some("done")),
            &set(&["bugs", "done"])
        ));
        assert!(shows(&issue(&["p0", "bugs"], None), &set(&["p0", "bugs"])));
        assert!(!shows(&issue(&["bugs"], None), &set(&["p0", "bugs"])));
    }

    /// An issue made today says its time, one made the day before says
    /// yesterday, and an older one its date.
    #[test]
    fn when_an_issue_was_made_reads_as_a_day_and_a_time() {
        // 2026-11-05 04:31 UTC.
        let made = 1_793_853_060;
        assert_eq!(created_label(made, made + 3600), "Today 04:31");
        assert_eq!(created_label(made, made + 86_400), "Yesterday 04:31");
        assert_eq!(created_label(made, made + 5 * 86_400), "Nov 5 04:31");
        assert_eq!(created_label(0, made), "Jan 1 00:00");
        // 2024-02-29 23:59 UTC, a leap day.
        assert_eq!(created_label(1_709_251_140, made), "Feb 29 23:59");
    }

    #[test]
    fn github_issue_references_parse_from_slug_hash_or_url() {
        assert_eq!(
            parse_github_issue_ref("cfcosta/api#19", None),
            Some(("cfcosta/api".into(), 19))
        );
        assert_eq!(
            parse_github_issue_ref("#42", Some("cfcosta/web")),
            Some(("cfcosta/web".into(), 42))
        );
        assert_eq!(
            parse_github_issue_ref("42", Some("cfcosta/web")),
            Some(("cfcosta/web".into(), 42))
        );
        assert_eq!(
            parse_github_issue_ref(
                "https://github.com/cfcosta/heiko/issues/108",
                None
            ),
            Some(("cfcosta/heiko".into(), 108))
        );
        assert_eq!(parse_github_issue_ref("#42", None), None);
        assert_eq!(parse_github_issue_ref("bad#42", None), None);
        assert_eq!(parse_github_issue_ref("", Some("cfcosta/web")), None);
    }
}
