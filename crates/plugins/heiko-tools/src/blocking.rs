//! What the tools that read a tree share (find, grep, ls): each runs
//! on a blocking thread, from a path under the root.

use std::path::PathBuf;

use heiko_agent::{error::ToolError, tool::ToolCtx};
use tokio_util::sync::CancellationToken;

use crate::{ABORTED, path::Root};

/// Runs `run` with parsed `args` over `root`, off the async threads.
pub(crate) async fn run<A, R>(
    root: &Root,
    args: A,
    ctx: &ToolCtx,
    run: fn(&Root, A, &CancellationToken) -> Result<R, ToolError>,
) -> Result<R, ToolError>
where
    A: Send + 'static,
    R: Send + 'static,
{
    let root = root.clone();
    let cancel = ctx.cancel.clone();
    tokio::task::spawn_blocking(move || run(&root, args, &cancel)).await?
}

/// Where a call starts: `path` under `root`, or the root itself, which
/// must exist. A call cancelled already stops here.
pub(crate) fn start(
    root: &Root,
    path: Option<&str>,
    cancel: &CancellationToken,
) -> Result<PathBuf, ToolError> {
    if cancel.is_cancelled() {
        return Err(ToolError::from(ABORTED));
    }
    let start = root.resolve_checked(path.unwrap_or("."))?;
    if !start.exists() {
        return Err(ToolError::from(format!(
            "Path not found: {}",
            start.display()
        )));
    }
    Ok(start)
}
