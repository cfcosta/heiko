//! Fetching from a remote without the git binary: gix speaks the smart
//! HTTP protocol itself, over reqwest and rustls. A checkout's Git store
//! keeps upstream's branches as `git clone` does, under
//! `refs/remotes/origin/`, and its tags as tags; jj imports them as
//! `<branch>@origin`.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io,
    path::Path,
    sync::atomic::AtomicBool,
};

use gix::{
    bstr::{BStr, BString, ByteSlice as _},
    credentials::{
        helper::Action,
        protocol::{Context, Outcome},
    },
    refs::{
        FullName,
        Target,
        transaction::{Change, LogChange, PreviousValue, RefEdit, RefLog},
    },
    sec::identity::Account,
};

use crate::checkout::REMOTE;

/// Why a clone or a fetch failed, and from where.
#[derive(Debug, thiserror::Error)]
pub enum CloneError {
    #[error("Cannot clone {url}: {source}")]
    Clone {
        url: String,
        source: Box<TransferError>,
    },
    #[error("Cannot open {}: {source}", path.display())]
    Open {
        path: std::path::PathBuf,
        source: gix::Error,
    },
    #[error("Cannot fetch from {url}: {source}")]
    Fetch {
        url: String,
        source: Box<TransferError>,
    },
}

/// The step of a clone or a fetch that failed, as gix reports it.
#[derive(Debug, thiserror::Error)]
pub enum TransferError {
    #[error(transparent)]
    Io(#[from] io::Error),
    /// Making the remote, connecting to it, and the transfer itself.
    #[error(transparent)]
    Git(#[from] gix::Error),
    /// Making the remote-tracking branches, tags and `origin/HEAD` the
    /// remote's.
    #[error("Cannot mirror the remote's refs: {0}")]
    Mirror(Box<dyn std::error::Error + Send + Sync>),
}

/// Where upstream's branches live in the Git store.
pub(crate) const TRACKING: &str = "refs/remotes/origin/";

/// Upstream's default branch, as `git clone` records it.
pub(crate) const ORIGIN_HEAD: &str = "refs/remotes/origin/HEAD";

/// Staging ref prefix used while fetching upstream tags so a fetch never
/// clobbers locally created tags before [`mirror`] reconciles ownership.
const FETCH_TAGS_PREFIX: &str = "refs/heiko/fetch-tags/";

/// File in `git_dir` recording upstream-owned tags (`name -> last-fetched OID`)
/// so [`mirror`] prunes only upstream-deleted tags and preserves local tags.
const UPSTREAM_TAGS_FILE: &str = "heiko-upstream-tags.json";

/// The refs a fetch writes: every branch of the remote as a
/// remote-tracking branch, and every tag into a temporary staging namespace
/// before [`mirror`] reconciles it with local tags.
const REFSPECS: [&str; 2] = [
    "+refs/heads/*:refs/remotes/origin/*",
    "+refs/tags/*:refs/heiko/fetch-tags/*",
];

/// Fetches every branch and tag of `url` into the Git store at
/// `git_dir`, and makes its remote-tracking branches, tags and
/// `origin/HEAD` the remote's: they move where the remote has them, and
/// go when the remote has deleted them. A `token` answers the server's
/// request for credentials (GitHub reads it as the password of any
/// user); nothing else is asked, and the token is not written into the
/// repository.
pub(crate) fn fetch_into(
    git_dir: &Path,
    url: &str,
    token: Option<&str>,
) -> Result<(), CloneError> {
    let repo = open(git_dir).map_err(|source| CloneError::Open {
        path: git_dir.to_owned(),
        source,
    })?;
    fetch(&repo, url, token).map_err(|source| CloneError::Fetch {
        url: url.to_owned(),
        source: Box::new(source),
    })
}

/// Opens the Git store at `git_dir` with a committer for its reflogs
/// when none is configured: a store with a working tree logs every ref
/// update, and gix refuses to without one.
pub(crate) fn open(git_dir: &Path) -> Result<gix::Repository, gix::Error> {
    let mut repo = gix::open(git_dir)?;
    // Fails only on a committer setting that does not parse, which the
    // ref edits then report.
    let _ = repo.committer_or_set_generic_fallback();
    Ok(repo)
}

/// [`fetch_into`]'s transfer, once the repository is open.
pub(crate) fn fetch(
    repo: &gix::Repository,
    url: &str,
    token: Option<&str>,
) -> Result<(), TransferError> {
    // reqwest's rustls needs a process-wide provider; a second install
    // is refused, which is fine.
    let _ = tokio_rustls::rustls::crypto::ring::default_provider()
        .install_default();
    // `HEAD` names no local ref: it only asks the remote to list its
    // `HEAD`, which `mirror` follows.
    let remote = repo
        .remote_at(url)?
        .with_fetch_tags(gix::remote::fetch::Tags::None)
        .with_refspecs(
            REFSPECS.into_iter().chain(["HEAD"]),
            gix::remote::Direction::Fetch,
        )?;
    let mut connection = remote.connect(gix::remote::Direction::Fetch)?;
    // Always install a credentials callback so gix never falls back to git's
    // askpass / terminal prompt (which hangs a GUI app on `Username for ...:`).
    connection.set_credentials(credentials_callback(token));
    let outcome = connection
        .prepare_fetch(gix::progress::Discard, Default::default())?
        .receive(gix::progress::Discard, &AtomicBool::new(false))?;
    let (branches, head) = listed(&outcome.ref_map.remote_refs);
    let mut fetched_tags = HashMap::new();
    {
        let references = repo
            .references()
            .map_err(|e| TransferError::Mirror(Box::new(e)))?;
        for reference in references
            .prefixed(FETCH_TAGS_PREFIX)
            .map_err(|e| TransferError::Mirror(Box::new(e)))?
        {
            let reference =
                reference.map_err(|e| TransferError::Mirror(Box::new(e)))?;
            if let Some(id) = reference.target().try_id().map(ToOwned::to_owned)
            {
                let short =
                    &reference.name().as_bstr()[FETCH_TAGS_PREFIX.len()..];
                fetched_tags.insert(BString::from(short), id);
            }
        }
    }
    mirror(repo, &branches, &fetched_tags, head).map_err(TransferError::Mirror)
}

/// What upstream's `HEAD` is, for [`mirror`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Head {
    /// Unknown: `origin/HEAD` stays as it is.
    Keep,
    /// A commit, not a branch: there is no default branch.
    Detached,
    /// The default branch, by its short name.
    Branch(BString),
}

/// The branches the remote listed, by name, and its `HEAD`.
fn listed(
    remote: &[gix::protocol::handshake::Ref],
) -> (HashSet<BString>, Head) {
    use gix::protocol::handshake::Ref;
    let (mut branches, mut head) = (HashSet::new(), Head::Keep);
    for reference in remote {
        let (name, ..) = reference.unpack();
        if let Some(branch) = name.strip_prefix(b"refs/heads/") {
            branches.insert(branch.into());
        }
        if name != "HEAD" {
            continue;
        }
        head = match reference {
            Ref::Symbolic { target, .. } | Ref::Unborn { target, .. } => {
                Head::of(target.as_bstr())
            }
            Ref::Direct { .. } | Ref::Peeled { .. } => Head::Detached,
        };
    }
    (branches, head)
}

impl Head {
    /// The `HEAD` that names the ref `target`: a branch under
    /// `refs/heads/`, or no branch.
    pub(crate) fn of(target: &BStr) -> Self {
        match target.strip_prefix(b"refs/heads/") {
            Some(branch) => Self::Branch(branch.into()),
            None => Self::Detached,
        }
    }
}

/// Reads the upstream-owned tag provenance map (`tag name -> last-fetched OID`)
/// from `git_dir/heiko-upstream-tags.json`.
fn read_upstream_tags(git_dir: &Path) -> io::Result<BTreeMap<String, String>> {
    let path = git_dir.join(UPSTREAM_TAGS_FILE);
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|error| io::Error::other(error.to_string())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Ok(BTreeMap::new())
        }
        Err(error) => Err(error),
    }
}

/// Atomically writes the upstream-owned tag provenance map to
/// `git_dir/heiko-upstream-tags.json`.
fn write_upstream_tags(
    git_dir: &Path,
    tags: &BTreeMap<String, String>,
) -> io::Result<()> {
    let path = git_dir.join(UPSTREAM_TAGS_FILE);
    let tmp = git_dir
        .join(format!("{UPSTREAM_TAGS_FILE}.tmp-{}", uuid::Uuid::now_v7()));
    let bytes = serde_json::to_vec_pretty(tags)
        .map_err(|error| io::Error::other(error.to_string()))?;
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, &path)
}

/// Makes the Git store's upstream refs the ones listed: deletes the
/// remote-tracking branches not in `branches`, reconciles `fetched_tags`
/// against upstream tag provenance (preserving local-only tags and local
/// same-name collisions, pruning only upstream-owned tags that upstream
/// deleted), cleans up any staging fetch-tag refs, and makes `origin/HEAD`
/// follow `head`: `head`'s remote-tracking branch, or none when
/// upstream's `HEAD` is detached.
pub(crate) fn mirror(
    repo: &gix::Repository,
    branches: &HashSet<BString>,
    fetched_tags: &HashMap<BString, gix::ObjectId>,
    head: Head,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let prev_owned = read_upstream_tags(repo.git_dir())?;
    let mut edits = Vec::new();
    let references = repo.references()?;

    for reference in references.prefixed(TRACKING)? {
        let reference = reference?;
        let full = reference.name().as_bstr();
        let short = &full[TRACKING.len()..];
        if full != ORIGIN_HEAD && !branches.contains(short) {
            edits.push(RefEdit {
                change: Change::Delete {
                    expected: PreviousValue::Any,
                    log: RefLog::AndReference,
                },
                name: reference.name().to_owned(),
                deref: false,
            });
        }
    }

    let mut current_tags: HashMap<String, (FullName, String)> = HashMap::new();
    for reference in references.prefixed("refs/tags/")? {
        let reference = reference?;
        let full = reference.name().as_bstr();
        let short = full["refs/tags/".len()..].to_str_lossy().into_owned();
        let hex = reference
            .target()
            .try_id()
            .map(|id| id.to_string())
            .unwrap_or_default();
        current_tags.insert(short, (reference.name().to_owned(), hex));
    }

    for reference in references.prefixed(FETCH_TAGS_PREFIX)? {
        let reference = reference?;
        edits.push(RefEdit {
            change: Change::Delete {
                expected: PreviousValue::Any,
                log: RefLog::AndReference,
            },
            name: reference.name().to_owned(),
            deref: false,
        });
    }

    let mut next_owned = BTreeMap::new();
    let mut fetched_names = HashSet::new();
    for (short, oid) in fetched_tags {
        let name = short.to_str_lossy().into_owned();
        let fetched_hex = oid.to_string();
        fetched_names.insert(name.clone());
        match current_tags.get(&name) {
            None => {
                let mut full = BString::from("refs/tags/");
                full.extend_from_slice(short.as_slice());
                edits.push(RefEdit {
                    change: Change::Update {
                        log: LogChange::default(),
                        expected: PreviousValue::Any,
                        new: Target::Object(*oid),
                    },
                    name: FullName::try_from(full)?,
                    deref: false,
                });
                next_owned.insert(name, fetched_hex);
            }
            Some((full_name, current_hex)) => {
                let upstream_owned = prev_owned
                    .get(&name)
                    .is_some_and(|prev| prev == current_hex);
                if upstream_owned {
                    if current_hex != &fetched_hex {
                        edits.push(RefEdit {
                            change: Change::Update {
                                log: LogChange::default(),
                                expected: PreviousValue::Any,
                                new: Target::Object(*oid),
                            },
                            name: full_name.clone(),
                            deref: false,
                        });
                    }
                    next_owned.insert(name, fetched_hex);
                }
            }
        }
    }

    for (name, (full_name, current_hex)) in &current_tags {
        if !fetched_names.contains(name) {
            let upstream_owned =
                prev_owned.get(name).is_some_and(|prev| prev == current_hex);
            if upstream_owned {
                edits.push(RefEdit {
                    change: Change::Delete {
                        expected: PreviousValue::Any,
                        log: RefLog::AndReference,
                    },
                    name: full_name.clone(),
                    deref: false,
                });
            }
        }
    }

    let change = match head {
        Head::Keep => None,
        Head::Detached => repo
            .try_find_reference(ORIGIN_HEAD)?
            .is_some()
            .then_some(Change::Delete {
                expected: PreviousValue::Any,
                log: RefLog::AndReference,
            }),
        Head::Branch(branch) => {
            let mut target = BString::from(TRACKING);
            target.extend_from_slice(&branch);
            Some(Change::Update {
                log: LogChange::default(),
                expected: PreviousValue::Any,
                new: Target::Symbolic(FullName::try_from(target)?),
            })
        }
    };
    if let Some(change) = change {
        edits.push(RefEdit {
            change,
            name: ORIGIN_HEAD.try_into()?,
            deref: false,
        });
    }
    repo.edit_references(edits)?;
    write_upstream_tags(repo.git_dir(), &next_owned)?;
    Ok(())
}

/// Makes [`REMOTE`] in the Git store at `git_dir` point at `url`, with
/// nothing else: a section left from before, with its refspecs, goes.
/// With no fetch refspec, a push never writes remote-tracking refs on
/// its own: heiko writes the one for trunk once its push is through.
pub(crate) fn set_remote(
    git_dir: &Path,
    url: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let repo = gix::open(git_dir)?;
    let mut config = repo.config_snapshot().clone();
    while config
        .remove_section("remote", Some(REMOTE.into()))
        .is_some()
    {}
    config
        .new_section("remote", Some(REMOTE.into()))?
        .push("url", Some(url.into()))?;
    jj_lib::git::save_git_config(&config)?;
    Ok(())
}

fn credentials_callback(
    token: Option<&str>,
) -> impl FnMut(Action) -> Result<Option<Outcome>, gix::Error> + 'static {
    let token = token.filter(|token| !token.is_empty()).map(str::to_owned);
    move |action| match action {
        Action::Get(context) => {
            Ok(token.as_deref().map(|token| answer(token, context)))
        }
        Action::Store(_) | Action::Erase(_) => Ok(None),
    }
}

fn answer(token: &str, context: Context) -> Outcome {
    Outcome {
        identity: Account {
            username: "x-access-token".into(),
            password: token.to_owned(),
            oauth_refresh_token: None,
        },
        next: context.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_callback_answers_with_token_and_never_stores() {
        let mut cb = credentials_callback(Some("ghp_secret"));
        let outcome = cb(Action::Get(Context::default()))
            .unwrap()
            .expect("returns credentials when token is set");
        assert_eq!(outcome.identity.username, "x-access-token");
        assert_eq!(outcome.identity.password, "ghp_secret");
        assert!(cb(outcome.next.store()).unwrap().is_none());
        assert!(cb(Action::Erase(BString::default())).unwrap().is_none());
    }

    #[test]
    fn credentials_callback_returns_none_without_token() {
        for token in [None, Some("")] {
            let mut cb = credentials_callback(token);
            assert!(cb(Action::Get(Context::default())).unwrap().is_none());
        }
    }
}
