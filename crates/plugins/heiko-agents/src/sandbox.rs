//! Bubblewrap launcher for a named agent's local MCP servers. Its single
//! writable directory is the agent's private home. It has no checkout.
//! Bind system programs and settings read-only and provide private
//! temporary files, device and process namespaces. Network is shared.

use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

use async_trait::async_trait;
use heiko_agent::launch::{Launch, Launcher};

/// Where an agent's home is, inside its sandbox.
pub const HOME: &str = "/home/agent";

/// The host's paths a sandbox sees, read-only, where they exist.
pub const SYSTEM: [&str; 9] = [
    "/usr",
    "/bin",
    "/sbin",
    "/lib",
    "/lib64",
    "/etc",
    "/run/current-system",
    "/run/systemd/resolve",
    "/nix",
];

/// The variables of heiko's own environment a command keeps: how it
/// finds programs, its locale and terminal, and the certificates it
/// trusts. `LC_*` are kept too.
pub const KEPT: [&str; 17] = [
    "PATH",
    "LANG",
    "LANGUAGE",
    "TZ",
    "TZDIR",
    "TERM",
    "COLORTERM",
    "PAGER",
    "GIT_PAGER",
    "MANPAGER",
    "LESS",
    "SHELL",
    "USER",
    "LOGNAME",
    "LOCALE_ARCHIVE",
    "SSL_CERT_FILE",
    "NIX_SSL_CERT_FILE",
];

/// Whether a command keeps `name` of heiko's environment.
pub fn kept(name: &OsStr) -> bool {
    name.to_str()
        .is_some_and(|name| KEPT.contains(&name) || name.starts_with("LC_"))
}

/// Prepare the agent's home and drop inherited variables outside `KEPT`.
pub fn words<'a>(
    bwrap: &Path,
    home: &Path,
    env: impl IntoIterator<Item = &'a OsStr>,
) -> Vec<OsString> {
    let mut words: Vec<OsString> = vec![
        bwrap.into(),
        "--unshare-all".into(),
        "--share-net".into(),
        "--die-with-parent".into(),
        "--new-session".into(),
    ];
    for path in SYSTEM {
        words.extend(["--ro-bind-try".into(), path.into(), path.into()]);
    }
    words.extend([
        "--dev".into(),
        "/dev".into(),
        "--proc".into(),
        "/proc".into(),
        "--tmpfs".into(),
        "/tmp".into(),
        "--bind".into(),
        home.into(),
        HOME.into(),
        "--chdir".into(),
        HOME.into(),
        "--setenv".into(),
        "HOME".into(),
        HOME.into(),
        "--setenv".into(),
        "TMPDIR".into(),
        "/tmp".into(),
    ]);
    for name in env {
        if !kept(name) && name != "HOME" && name != "TMPDIR" {
            words.extend(["--unsetenv".into(), name.to_owned()]);
        }
    }
    words.push("--".into());
    words
}

/// The first executable `bwrap` on `PATH`, if there is one.
pub fn find_bwrap() -> Option<PathBuf> {
    which::which("bwrap").ok()
}

/// Whether `bwrap` can make a sandbox here: one that runs `true`, with
/// the namespaces an agent's has. It can be installed and still not:
/// Ubuntu's AppArmor keeps unprivileged processes out of user
/// namespaces (`kernel.apparmor_restrict_unprivileged_userns`). If it
/// cannot, why, in bwrap's words.
pub fn check(bwrap: &Path) -> Result<(), String> {
    let out = std::process::Command::new(bwrap)
        .args(["--unshare-all", "--share-net", "--die-with-parent"])
        .args(["--ro-bind", "/", "/", "--", "true"])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| {
            format!("{} does not start: {error}", bwrap.display())
        })?;
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    let said = said.trim();
    Err(if said.is_empty() {
        format!("bwrap cannot make a sandbox here ({})", out.status)
    } else {
        format!("bwrap cannot make a sandbox here ({said})")
    })
}

type BwrapCache = Mutex<HashMap<Option<OsString>, Result<PathBuf, String>>>;

fn usable_bwrap_cache() -> &'static BwrapCache {
    static CACHE: OnceLock<BwrapCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The `bwrap` an agent's commands run in: the first on `PATH`, if it
/// can make a sandbox here ([`check`]). If not, why.
///
/// The probe result is cached process-wide per `PATH` so repeated host
/// starts do not fork/exec `bwrap ... true` each time.
pub fn usable_bwrap() -> Result<PathBuf, String> {
    let key = std::env::var_os("PATH");
    if let Some(cached) = usable_bwrap_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .cloned()
    {
        return cached;
    }
    let result = match find_bwrap() {
        Some(bwrap) => check(&bwrap).map(|()| bwrap),
        None => Err("bwrap (bubblewrap) is not installed".to_owned()),
    };
    usable_bwrap_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, result.clone());
    result
}

/// Async counterpart to [`usable_bwrap`], returning immediately on a cache hit
/// and offloading cold `bwrap` probing to `spawn_blocking`.
pub async fn usable_bwrap_async() -> Result<PathBuf, String> {
    let key = std::env::var_os("PATH");
    if let Some(cached) = usable_bwrap_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .cloned()
    {
        return cached;
    }
    tokio::task::spawn_blocking(usable_bwrap)
        .await
        .map_err(|error| format!("bwrap probe failed: {error}"))?
}

/// A stable launcher for one installation. Each grant supplies the
/// directory for its agent. A launcher change invalidates existing pools.
#[derive(Debug, Clone)]
pub struct Sandbox {
    pub bwrap: PathBuf,
}

#[async_trait]
impl Launcher for Sandbox {
    async fn launch(&self, dir: &Path) -> Launch {
        // bwrap binds only what exists: the home is made the first
        // time. Failing that, bwrap fails the command and says why.
        if let Err(error) = tokio::fs::create_dir_all(dir).await {
            eprintln!("heiko-agents: cannot make {}: {error}", dir.display());
        }
        let env: Vec<OsString> =
            std::env::vars_os().map(|(name, _)| name).collect();
        Launch {
            prefix: words(
                &self.bwrap,
                dir,
                env.iter().map(OsString::as_os_str),
            ),
            env: Vec::new(),
        }
    }
}
