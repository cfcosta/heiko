//! A run's tools among its project's repositories
//! (`docs/reference/tools.md`, "Paths in a project's repositories"): the
//! home's files at plain paths, another repository's by
//! `@<repository>/`, and no path into one the run was not allowed into.
//! On real directories (`docs/reference/testing.md`, "heiko-tools").

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
#![cfg(unix)]

use std::{
    collections::BTreeMap,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use hegel::{TestCase, generators as gs};
use heiko_agent::{
    error::ToolError,
    tool::{AgentTool, RunId, ToolCtx, ToolOutput, ToolUpdates},
};
use heiko_ai::message::InputBlock;
use heiko_tools_host::{
    Tools,
    ToolsHost,
    edit::Edit,
    path::Root,
    write::Write,
};
use heiko_ui_plugin::{
    ENTER_REPOSITORY,
    HostCx,
    HostHalf as _,
    PluginHost as _,
    ProjectCtx,
    ProjectId,
    RepoCtx,
    RepoId,
    RunCtx,
    RunKind,
    RunRepos,
    Services,
    WorkspaceDir,
    services::names,
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

/// The names a generated project's repositories take. Two differ only
/// in the apostrophe, as a macOS variant of a name does, and one has a
/// space, which a model may write as another Unicode space.
const NAMES: [&str; 6] =
    ["agent", "plugins", "docs", "my repo", "it's", "it\u{2019}s"];

/// The repository of no project.
const STRANGER: &str = "nowhere";

/// A project on disk and a run of it.
struct Project {
    /// Kept for the directory's life.
    _tmp: tempfile::TempDir,
    base: PathBuf,
    /// Every repository, the home first.
    all: Vec<RepoCtx>,
    repos: RunRepos,
}

/// Where the run's workspace in `repo` is.
fn workspace(repo: &RepoCtx) -> PathBuf {
    repo.workspaces.join("run")
}

/// The repository `name` under `base`, with a folder of the person's
/// own when `folder`: its checkout, its workspaces and that folder are
/// apart, each with a `file.txt`, and so is the run's workspace there.
fn repo_at(base: &Path, name: &str, folder: bool) -> RepoCtx {
    let repo = RepoCtx {
        id: RepoId(name.into()),
        project: ProjectId("project".into()),
        remote: None,
        folder: folder.then(|| base.join("folders").join(name)),
        name: name.into(),
        checkout: base.join("checkouts").join(name),
        dir: base.join("heiko").join(name),
        workspaces: base.join("ws").join(name),
    };
    let dirs = [
        Some(repo.checkout.clone()),
        Some(workspace(&repo)),
        repo.folder.clone(),
    ];
    for dir in dirs.into_iter().flatten() {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("file.txt"), format!("{name}\n")).unwrap();
    }
    repo
}

impl Project {
    /// A project of `names`, the home first; `folders` and `allowed`
    /// say, by position, which have a folder and which of the others
    /// the run works in.
    fn new(names: &[&str], folders: &[bool], allowed: &[bool]) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        let all: Vec<RepoCtx> = names
            .iter()
            .enumerate()
            .map(|(at, name)| {
                repo_at(&base, name, folders.get(at).copied().unwrap_or(false))
            })
            .collect();
        let repos = RunRepos::new(
            all[0].clone(),
            workspace(&all[0]),
            all[1..].iter().cloned(),
        );
        for (at, repo) in all.iter().enumerate().skip(1) {
            if allowed.get(at).copied().unwrap_or(false) {
                assert!(repos.allow(&repo.name, workspace(repo)));
            }
        }
        Self {
            _tmp: tmp,
            base,
            all,
            repos,
        }
    }

    fn home(&self) -> PathBuf {
        workspace(&self.all[0])
    }

    /// The run's root, with `~` at the project's base.
    fn root(&self) -> Root {
        Root::new(self.home())
            .with_home(&self.base)
            .with_repos(self.repos.clone())
    }

    /// The same root with no repositories given: as paths resolved
    /// before a project had several.
    fn plain(&self) -> Root {
        Root::new(self.home()).with_home(&self.base)
    }

    /// Whether the run works in `repo`, asked of the run's repositories.
    fn works_in(&self, repo: &RepoCtx) -> bool {
        self.repos.get(&repo.name).unwrap().dir.is_some()
    }

    /// The repository the run does not work in that holds `path`, by
    /// the test's own account of where each is.
    fn refused(&self, path: &Path) -> Option<&RepoCtx> {
        self.all.iter().find(|repo| {
            !self.works_in(repo)
                && [
                    Some(&repo.checkout),
                    Some(&repo.workspaces),
                    repo.folder.as_ref(),
                ]
                .into_iter()
                .flatten()
                .any(|root| path.starts_with(root))
        })
    }

    /// Every file under the base, with what it holds.
    fn files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    out.insert(path.clone(), Vec::new());
                    walk(&path, out);
                } else {
                    let bytes = std::fs::read(&path).unwrap();
                    out.insert(path, bytes);
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.base, &mut out);
        out
    }
}

/// `.` and `..` taken out, as the resolver does it.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// A project of two to four repositories with distinct names, some with
/// a folder, and a random subset of the others allowed.
fn draw_project(tc: &TestCase) -> Project {
    let count = tc.draw(gs::integers::<usize>().min_value(2).max_value(4));
    let mut pool = NAMES.to_vec();
    let mut names = Vec::new();
    for _ in 0..count {
        let at =
            tc.draw(gs::integers::<usize>().max_value(pool.len() - 1));
        names.push(pool.remove(at));
    }
    let folders: Vec<bool> =
        (0..count).map(|_| tc.draw(gs::booleans())).collect();
    let allowed: Vec<bool> =
        (0..count).map(|_| tc.draw(gs::booleans())).collect();
    Project::new(&names, &folders, &allowed)
}

/// A repository's name: most often one of the project's, or one of the
/// pool's that is not, or a stranger's.
fn draw_name(tc: &TestCase, project: &Project) -> String {
    let mut names = NAMES.to_vec();
    names.push(STRANGER);
    for _ in 0..3 {
        names.extend(project.all.iter().map(|repo| repo.name.as_str()));
    }
    tc.draw(gs::sampled_from(names)).to_owned()
}

/// A relative path of up to four parts: names of files and directories
/// there are, `.`, `..`, and repositories' names. Empty at times.
fn draw_rel(tc: &TestCase, parents: bool) -> String {
    let mut parts = vec!["file.txt", "sub", "new.txt", ".", "run", "ws"];
    parts.extend(NAMES);
    if parents {
        parts.extend(["..", "..", ".."]);
    }
    let rel: Vec<&str> =
        tc.draw(gs::vecs(gs::sampled_from(parts)).max_size(4));
    rel.join("/")
}

/// How a model may write a path.
#[derive(Debug, Clone, Copy, hegel::PrettyPrintable)]
enum Form {
    /// `sub/file.txt`.
    Plain,
    /// `@docs/sub/file.txt`, or `@docs`.
    AtName,
    /// The absolute path of somewhere in a repository.
    Absolute,
    /// `../../docs/run/file.txt`: out of the home by `..`.
    Parents,
    /// `~/ws/docs/file.txt`.
    Tilde,
    /// `file:///…`.
    FileUrl,
    /// `@/…`: a mention of an absolute path.
    AtAbsolute,
    /// `@plugins/../../docs/run/file.txt`: into one repository by name
    /// and out of it by `..`.
    AtNameParents,
}

/// A path as a model may give it, in any [`Form`], at times with a
/// Unicode space for each plain one.
fn draw_input(tc: &TestCase, project: &Project) -> String {
    let form = tc.draw(gs::sampled_from(vec![
        Form::Plain,
        Form::AtName,
        Form::Absolute,
        Form::Parents,
        Form::Tilde,
        Form::FileUrl,
        Form::AtAbsolute,
        Form::AtNameParents,
    ]));
    let name = draw_name(tc, project);
    let rel = draw_rel(tc, true);
    // Somewhere under the base, as its parts.
    let kind = tc.draw(gs::sampled_from(vec![
        "checkouts",
        "ws",
        "folders",
        "heiko",
    ]));
    let under = format!("{kind}/{name}/{rel}");
    let base = project.base.to_str().unwrap();
    let input = match form {
        Form::Plain => rel,
        Form::AtName if rel.is_empty() && tc.draw(gs::booleans()) => {
            format!("@{name}")
        }
        Form::AtName => format!("@{name}/{rel}"),
        Form::Absolute => format!("{base}/{under}"),
        // The home is at `ws/<home>/run`.
        Form::Parents => format!("../../../{under}"),
        Form::Tilde => format!("~/{under}"),
        Form::FileUrl => format!("file://{base}/{under}"),
        Form::AtAbsolute => format!("@{base}/{under}"),
        // A workspace is at `ws/<repository>/run`. Out of one the run
        // works in, when there is one, as that is the way around.
        Form::AtNameParents => {
            let entered = project.all[1..]
                .iter()
                .find(|repo| project.works_in(repo))
                .map(|repo| repo.name.clone())
                .unwrap_or_else(|| draw_name(tc, project));
            format!("@{entered}/../../../{under}")
        }
    };
    tc.event(format!("{form:?}"));
    if tc.draw(gs::booleans()) {
        input.replace(' ', "\u{00A0}")
    } else {
        input
    }
}

/// Where `input` should resolve, by the scheme as the reference states
/// it, or the repository it is refused for.
fn expected<'a>(
    project: &'a Project,
    input: &str,
) -> Result<PathBuf, &'a RepoCtx> {
    let typed = input.replace('\u{00A0}', " ");
    let other = typed.strip_prefix('@').and_then(|rest| {
        let (name, path) = rest.split_once('/').unwrap_or((rest, ""));
        let repo = project.all[1..].iter().find(|repo| repo.name == name)?;
        Some((repo, path.to_owned()))
    });
    let path = match other {
        Some((repo, _)) if !project.works_in(repo) => return Err(repo),
        Some((repo, path)) => normalize(&workspace(repo).join(path)),
        None => project.plain().resolve(input),
    };
    match project.refused(&path) {
        Some(repo) => Err(repo),
        None => Ok(path),
    }
}

/// For any project with any of its repositories allowed, and any path:
/// the three checked resolvers agree; a path never resolves into a
/// repository the run was not allowed into; a refusal names that
/// repository and the tool to ask with; and every other path resolves
/// where the scheme says, the home's plain paths as they did before.
#[hegel::test(test_cases = 300)]
fn a_path_resolves_only_into_an_allowed_repository(tc: TestCase) {
    let project = draw_project(&tc);
    let root = project.root();
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(8));
    for _ in 0..count {
        let input = draw_input(&tc, &project);
        let checked = root.resolve_checked(&input);
        let read = root.resolve_read_checked(&input);
        let later =
            heiko_testing::block_on(root.resolve_checked_async(&input));
        assert_eq!(checked, later, "{input:?}");
        assert_eq!(checked.is_ok(), read.is_ok(), "{input:?}");
        match (&checked, expected(&project, &input)) {
            (Ok(path), Ok(expected)) => {
                tc.event("resolved");
                assert_eq!(path, &expected, "{input:?}");
                assert!(project.refused(path).is_none(), "{input:?}");
                // What is read may be a macOS variant of the name, and
                // still nothing of a repository not entered.
                let read = read.unwrap();
                assert!(
                    project.refused(&read).is_none(),
                    "{input:?} read {read:?}"
                );
            }
            (Err(error), Err(repo)) => {
                tc.event("refused");
                assert_eq!(
                    error,
                    &format!(
                        "path is in the repository {}, which this run \
                         has not entered: ask with the {ENTER_REPOSITORY} \
                         tool first: {input}",
                        repo.name
                    )
                );
                assert_eq!(read.unwrap_err(), *error);
            }
            (got, expected) => {
                panic!("{input:?}: got {got:?}, expected {expected:?}")
            }
        }
    }
}

/// With no other repository, or with none the run is kept out of, a
/// path that names no other repository resolves exactly as a root with
/// no repositories resolves it: nothing changed for the home.
#[hegel::test(test_cases = 200)]
fn the_homes_paths_resolve_as_before(tc: TestCase) {
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
    let names = &NAMES[..count];
    let project = Project::new(names, &[], &[true, true, true]);
    let (root, plain) = (project.root(), project.plain());
    let input = draw_input(&tc, &project);
    let typed = input.replace('\u{00A0}', " ");
    let names_another = names[1..].iter().any(|name| {
        typed == format!("@{name}") || typed.starts_with(&format!("@{name}/"))
    });
    tc.assume(!names_another);
    assert_eq!(root.resolve_checked(&input), Ok(plain.resolve(&input)));
    assert_eq!(
        root.resolve_read_checked(&input),
        Ok(plain.resolve_read(&input))
    );
}

/// A repository the run is kept out of is refused by `@<repository>/`
/// and by its absolute paths; once the host allows the run in, the
/// same root resolves both, the first in the run's workspace there.
#[hegel::test(test_cases = 100)]
fn allowing_a_repository_opens_its_paths(tc: TestCase) {
    let project = draw_project(&tc);
    let root = project.root();
    let kept_out: Vec<&RepoCtx> = project.all[1..]
        .iter()
        .filter(|repo| !project.works_in(repo))
        .collect();
    tc.assume(!kept_out.is_empty());
    let at =
        tc.draw(gs::integers::<usize>().max_value(kept_out.len() - 1));
    let repo = kept_out[at];
    let rel = draw_rel(&tc, false);
    let by_name = format!("@{}/{rel}", repo.name);
    let absolute = repo.checkout.join("file.txt");
    let absolute = absolute.to_str().unwrap();
    for input in [by_name.as_str(), absolute] {
        let error = root.resolve_checked(input).unwrap_err();
        assert!(error.contains(ENTER_REPOSITORY), "{error}");
        assert!(error.contains(&repo.name), "{error}");
    }

    // The host's own handle: the root holds a clone of it.
    assert!(project.repos.allow(&repo.name, workspace(repo)));
    let resolved = root.resolve_checked(&by_name).unwrap();
    assert_eq!(resolved, normalize(&workspace(repo).join(&rel)));
    assert_eq!(root.resolve_checked(absolute), Ok(PathBuf::from(absolute)));
}

fn failed(error: &ToolError) -> String {
    match error {
        ToolError::Output(output) => text_of(output),
        other => other.to_string(),
    }
}

fn text_of(output: &ToolOutput) -> String {
    match &output.content[0] {
        InputBlock::Text(text) => text.text.clone(),
        InputBlock::Image(_) => panic!("expected a text block"),
    }
}

/// A path the run's tools refuse adds nothing and changes nothing:
/// `write` and `edit` on a refused path fail naming the tool to ask
/// with, and every file under the project is as it was.
#[hegel::test(test_cases = 100)]
fn a_refused_path_adds_nothing(tc: TestCase) {
    let project = draw_project(&tc);
    let root = project.root();
    // One the run is kept out of, or the first other when it works in
    // them all: then nothing is refused, and the case says nothing.
    let repo = project.all[1..]
        .iter()
        .find(|repo| !project.works_in(repo))
        .unwrap_or(&project.all[1]);
    let rel = draw_rel(&tc, false);
    let base = project.base.to_str().unwrap();
    let name = &repo.name;
    let input = tc.draw(gs::sampled_from(vec![
        format!("@{name}/{rel}"),
        format!("{base}/checkouts/{name}/{rel}"),
        format!("../../{name}/run/{rel}"),
        format!("~/ws/{name}/{rel}"),
        format!("file://{base}/ws/{name}/run/{rel}"),
    ]));
    if project.works_in(repo) {
        tc.event("all allowed");
        assert!(root.resolve_checked(&input).is_ok());
        return;
    }
    assert!(expected(&project, &input).is_err(), "{input:?}");
    let before = project.files();
    let wrote = heiko_testing::block_on(Write::new(root.clone()).call(
        json!({"path": input, "content": "added\n"}),
        ToolCtx::detached(),
    ));
    let edited = heiko_testing::block_on(Edit::new(root).call(
        json!({
            "path": input,
            "edits": [{"oldText": "\n", "newText": " changed\n"}],
        }),
        ToolCtx::detached(),
    ));
    for error in [wrote.unwrap_err(), edited.unwrap_err()] {
        let error = failed(&error);
        assert!(error.contains(ENTER_REPOSITORY), "{error}");
    }
    assert_eq!(project.files(), before);
}

/// Pinned: `@<repository>/..` and on is no way around the refusal. The
/// path leaves the allowed repository's workspace and lands in one the
/// run is kept out of.
#[test]
fn parents_from_an_allowed_repository_do_not_reach_a_refused_one() {
    let project =
        Project::new(&["agent", "plugins", "docs"], &[], &[false, true]);
    let root = project.root();
    assert_eq!(
        root.resolve_checked("@plugins/../../docs/run/file.txt"),
        Err("path is in the repository docs, which this run has not \
             entered: ask with the enter_repository tool first: \
             @plugins/../../docs/run/file.txt"
            .to_owned())
    );
    // Out of it and back in is still the allowed one's.
    assert_eq!(
        root.resolve_checked("@plugins/../run/file.txt"),
        Ok(project.base.join("ws/plugins/run/file.txt"))
    );
}

/// Pinned: a file that is not there is retried as macOS would have
/// named it, and a variant of the name is another path. One that lies
/// in a repository the run is kept out of is not read.
#[test]
fn a_macos_variant_of_a_name_does_not_reach_a_refused_repository() {
    let project = Project::new(&["agent", "it\u{2019}s"], &[], &[]);
    let root = project.root();
    // `it's` is no repository's: the typed path is outside them all,
    // and no file is there. Its curly variant is the refused one's.
    let typed = project.base.join("checkouts/it's/file.txt");
    let variant = project.base.join("checkouts/it\u{2019}s/file.txt");
    assert!(variant.exists() && !typed.exists());
    assert_eq!(project.plain().resolve_read(typed.to_str().unwrap()), variant);
    assert_eq!(root.resolve_read_checked(typed.to_str().unwrap()), Ok(typed));
}

/// Pinned: the name after `@` is read with Unicode spaces as plain
/// ones, like the rest of the path.
#[test]
fn a_repositorys_name_is_read_with_unicode_spaces_cleaned() {
    let project = Project::new(&["agent", "my repo", "docs"], &[], &[false, true]);
    let root = project.root();
    assert_eq!(
        root.resolve_checked("@my\u{00A0}repo/file.txt"),
        Ok(project.base.join("ws/my repo/run/file.txt"))
    );
    assert!(root.resolve_checked("@docs/a\u{00A0}b").is_err());
}

/// Pinned: `@<name>` of the home, or of no repository of the project,
/// is a mention of the home's file, as it was.
#[test]
fn a_mention_of_the_homes_file_keeps_its_meaning() {
    let project = Project::new(&["agent", "docs"], &[], &[]);
    let root = project.root();
    let home = project.home();
    assert_eq!(root.resolve_checked("@src/lib.rs"), Ok(home.join("src/lib.rs")));
    assert_eq!(root.resolve_checked("@agent/x"), Ok(home.join("agent/x")));
    assert_eq!(root.resolve_checked("@docs.md"), Ok(home.join("docs.md")));
    // An agent's sandbox is given no repositories, and keeps its own.
    let confined = Root::confined(&home).with_repos(project.repos.clone());
    assert_eq!(confined, Root::confined(&home));
    assert_eq!(confined.resolve_checked("@docs/x"), Ok(home.join("docs/x")));
}

fn ctx() -> ToolCtx {
    let (updates, _) = ToolUpdates::channel("call_1");
    ToolCtx::new(CancellationToken::new(), updates, RunId("run_1".into()))
}

/// The run's real tools, as the host half builds them from the run's
/// services, on a project of three repositories: the run reads, writes
/// and runs a command in the one it was allowed into, is refused in the
/// other by every tool, and works there too once the host allows it.
#[test]
fn a_runs_tools_work_in_an_allowed_repository_and_refuse_another() {
    let project =
        Project::new(&["agent", "plugins", "docs"], &[], &[false, true]);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
    let context = ProjectCtx {
        id: ProjectId("project".into()),
        name: "project".into(),
        repos: project.all.clone(),
    };
    let cx = HostCx::new(
        store,
        runtime.handle().clone(),
        Services::default(),
        project.base.clone(),
        vec![context.clone()],
        Arc::new(|_| {}),
    );
    let host = runtime.block_on(Tools::new(&cx)).unwrap();
    let run = RunCtx {
        repos: vec![project.all[0].clone()],
        project: context,
        services: Services::default()
            .with(WorkspaceDir(project.home()))
            .offer(names::RUN_REPOS, project.repos.clone()),
        ..heiko_ui_plugin::testing::run_ctx(RunKind::Chat)
    };
    let plugins = runtime.block_on(ToolsHost.run_tools(&host, &run, &())).unwrap();
    let tools: Vec<Arc<dyn AgentTool>> =
        plugins.iter().flat_map(|plugin| plugin.tools()).collect();
    let call = |name: &str, args: serde_json::Value| {
        let tool = tools.iter().find(|tool| tool.name() == name).unwrap();
        runtime
            .block_on(tool.call(args, ctx()))
            .map(|output| text_of(&output))
            .map_err(|error| failed(&error))
    };
    let refusal = |input: &str| {
        Err(format!(
            "path is in the repository docs, which this run has not \
             entered: ask with the enter_repository tool first: {input}"
        ))
    };
    let plugins_dir = project.base.join("ws/plugins/run");
    let docs_dir = project.base.join("ws/docs/run");

    // The home, by plain paths.
    assert_eq!(call("read", json!({"path": "file.txt"})).unwrap(), "agent\n");

    // The repository it was allowed into.
    assert_eq!(
        call("read", json!({"path": "@plugins/file.txt"})).unwrap(),
        "plugins\n"
    );
    call("write", json!({"path": "@plugins/sub/new.txt", "content": "one\n"}))
        .unwrap();
    call(
        "edit",
        json!({
            "path": "@plugins/sub/new.txt",
            "edits": [{"oldText": "one", "newText": "two"}],
        }),
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(plugins_dir.join("sub/new.txt")).unwrap(),
        "two\n"
    );
    let printed =
        call("exec_command", json!({"cmd": "pwd", "workdir": "@plugins"}))
            .unwrap();
    assert!(printed.contains(plugins_dir.to_str().unwrap()), "{printed}");
    let listed = call("ls", json!({"path": "@plugins"})).unwrap();
    assert!(listed.contains("file.txt") && listed.contains("sub/"), "{listed}");
    let found =
        call("find", json!({"pattern": "*.txt", "path": "@plugins"})).unwrap();
    assert!(found.contains("sub/new.txt"), "{found}");
    let matched =
        call("grep", json!({"pattern": "two", "path": "@plugins"})).unwrap();
    assert!(matched.contains("sub/new.txt:1: two"), "{matched}");

    // The one it was not: every tool refuses, by name and by path.
    let before = project.files();
    let absolute = project.base.join("checkouts/docs/file.txt");
    let absolute = absolute.to_str().unwrap();
    for path in ["@docs/file.txt", "@docs", "../../docs/run/file.txt", absolute]
    {
        assert_eq!(call("read", json!({"path": path})), refusal(path));
        assert_eq!(
            call("write", json!({"path": path, "content": "x"})),
            refusal(path)
        );
        assert_eq!(
            call(
                "edit",
                json!({"path": path, "edits": [{"oldText": "docs", "newText": "x"}]})
            ),
            refusal(path)
        );
        assert_eq!(call("ls", json!({"path": path})), refusal(path));
        assert_eq!(
            call("find", json!({"pattern": "*", "path": path})),
            refusal(path)
        );
        assert_eq!(
            call("grep", json!({"pattern": "docs", "path": path})),
            refusal(path)
        );
        assert_eq!(
            call("exec_command", json!({"cmd": "pwd", "workdir": path})),
            refusal(path)
        );
    }
    assert_eq!(project.files(), before);

    // A search from above them all leaves its files out.
    let base = project.base.to_str().unwrap();
    let found = call("find", json!({"pattern": "file.txt", "path": base})).unwrap();
    assert!(found.contains("ws/plugins/run/file.txt"), "{found}");
    assert!(!found.contains("docs"), "{found}");
    let matched = call("grep", json!({"pattern": "^docs$", "path": base}));
    assert_eq!(matched.unwrap(), "No matches found");

    // The person lets the run in: the host says so, and the same tools
    // work there at their next call.
    assert!(project.repos.allow("docs", docs_dir.clone()));
    assert_eq!(
        call("read", json!({"path": "@docs/file.txt"})).unwrap(),
        "docs\n"
    );
    assert_eq!(call("read", json!({"path": absolute})).unwrap(), "docs\n");
    let printed =
        call("exec_command", json!({"cmd": "pwd", "workdir": "@docs"})).unwrap();
    assert!(printed.contains(docs_dir.to_str().unwrap()), "{printed}");
}
