//! Tool output too large for the model: what it costs in tokens, cut in
//! the middle to fit, and kept whole in a file the model can read back.

use std::{
    fs::File,
    io::{self, Write as _},
    os::unix::fs::OpenOptionsExt as _,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

/// Tokens in `text`, at four characters a token, rounded up.
pub fn estimate_tokens(text: &str) -> u64 {
    (text.chars().count() as u64).div_ceil(4)
}

/// `text` cut in the middle to fit a token budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cut<'a> {
    Whole,
    Cut {
        head: &'a str,
        tail: &'a str,
        original_tokens: u64,
        removed_tokens: u64,
    },
}

/// Cuts `text` to `max_tokens`, keeping half the budget's characters
/// from each end, at character boundaries.
pub fn cut(text: &str, max_tokens: u64) -> Cut<'_> {
    let original_tokens = estimate_tokens(text);
    if original_tokens <= max_tokens {
        return Cut::Whole;
    }
    let chars = text.chars().count();
    let keep = (max_tokens.saturating_mul(4)).min(chars as u64) as usize;
    let head_chars = keep / 2;
    let tail_chars = keep - head_chars;
    let head_end = text
        .char_indices()
        .nth(head_chars)
        .map_or(text.len(), |(at, _)| at);
    let tail_start = if tail_chars == 0 {
        text.len()
    } else {
        text.char_indices()
            .nth(chars - tail_chars)
            .map_or(text.len(), |(at, _)| at)
    };
    Cut::Cut {
        head: &text[..head_end],
        tail: &text[tail_start..],
        original_tokens,
        removed_tokens: estimate_tokens(&text[head_end..tail_start]),
    }
}

/// `full`, cut to `max_tokens` with a notice of the cut, the line count
/// and where `save` kept the whole text; `full` itself when it fits.
pub fn truncated(
    full: &str,
    max_tokens: u64,
    save: impl FnOnce(&str) -> io::Result<PathBuf>,
) -> String {
    let Cut::Cut {
        head,
        tail,
        original_tokens,
        removed_tokens,
    } = cut(full, max_tokens)
    else {
        return full.to_owned();
    };
    let lines = full.lines().count().max(1);
    let saved = match save(full) {
        Ok(path) => format!(
            "[Full output: {} (read it with offset/limit)]",
            path.display()
        ),
        Err(error) => format!("[Full output could not be saved: {error}]"),
    };
    format!(
        "Warning: truncated output (original token count: \
         {original_tokens})\nTotal output lines: {lines}\n\n{head}…\
         {removed_tokens} tokens truncated…{tail}\n\n{saved}"
    )
}

/// Async counterpart to [`truncated`], saving spilled output via an async
/// closure without blocking a Tokio worker thread.
pub async fn truncated_async<F, Fut>(
    full: &str,
    max_tokens: u64,
    save: F,
) -> String
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = io::Result<PathBuf>>,
{
    let Cut::Cut {
        head,
        tail,
        original_tokens,
        removed_tokens,
    } = cut(full, max_tokens)
    else {
        return full.to_owned();
    };
    let lines = full.lines().count().max(1);
    let saved = match save(full.to_owned()).await {
        Ok(path) => format!(
            "[Full output: {} (read it with offset/limit)]",
            path.display()
        ),
        Err(error) => format!("[Full output could not be saved: {error}]"),
    };
    format!(
        "Warning: truncated output (original token count: \
         {original_tokens})\nTotal output lines: {lines}\n\n{head}…\
         {removed_tokens} tokens truncated…{tail}\n\n{saved}"
    )
}

/// Where output too large for the model is kept: new files
/// `<prefix>-<hex>.<extension>` in a directory, readable by their owner
/// only, since the directory may be shared.
#[derive(Debug, Clone)]
pub struct Spill {
    dir: PathBuf,
    prefix: String,
}

impl Spill {
    pub fn new(dir: impl Into<PathBuf>, prefix: impl Into<String>) -> Self {
        Self {
            dir: dir.into(),
            prefix: prefix.into(),
        }
    }

    /// Files in `$TMPDIR`.
    pub fn temp(prefix: impl Into<String>) -> Self {
        Self::new(std::env::temp_dir(), prefix)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// A new, empty file, never one already there.
    pub fn create(&self, extension: &str) -> io::Result<(PathBuf, File)> {
        loop {
            let path = self.dir.join(format!(
                "{}-{}.{extension}",
                self.prefix,
                unique()
            ));
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
            {
                Ok(file) => return Ok((path, file)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    continue;
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// A new file holding `bytes`, removing the partial file on write error.
    pub fn write(&self, bytes: &[u8], extension: &str) -> io::Result<PathBuf> {
        let (path, mut file) = self.create(extension)?;
        if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all())
        {
            let _ = std::fs::remove_file(&path);
            return Err(error);
        }
        Ok(path)
    }

    /// Async counterpart to [`Self::create`].
    pub async fn create_async(
        &self,
        extension: &str,
    ) -> io::Result<(PathBuf, tokio::fs::File)> {
        loop {
            let path = self.dir.join(format!(
                "{}-{}.{extension}",
                self.prefix,
                unique()
            ));
            let mut opts = tokio::fs::OpenOptions::new();
            opts.write(true).create_new(true).mode(0o600);
            match opts.open(&path).await {
                Ok(file) => return Ok((path, file)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    continue;
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Async counterpart to [`Self::write`], writing and syncing through
    /// tokio's files and removing the partial file on error.
    pub async fn write_async(
        &self,
        bytes: &[u8],
        extension: &str,
    ) -> io::Result<PathBuf> {
        use tokio::io::AsyncWriteExt as _;
        let (path, mut file) = self.create_async(extension).await?;
        let res = async {
            file.write_all(bytes).await?;
            file.sync_all().await
        }
        .await;
        if let Err(error) = res {
            let _ = tokio::fs::remove_file(&path).await;
            return Err(error);
        }
        Ok(path)
    }
}

/// A hex token no other call in this process gives, and unlikely in
/// another's: process id, clock nanos, and a monotonic counter kept in
/// disjoint fields so they can never cancel out.
fn unique() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos()) as u64;
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{:08x}{:016x}{:016x}", std::process::id(), nanos, counter)
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use hegel::generators as gs;

    use super::*;

    #[tokio::test]
    async fn spill_write_async_and_truncated_async_match_sync() {
        let dir = tempfile::tempdir().unwrap();
        let spill = Spill::new(dir.path(), "test-spill");
        let payload = "line\n".repeat(400);

        let path = spill.write_async(payload.as_bytes(), "txt").await.unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), payload);

        let out = truncated_async(&payload, 20, |full| {
            let spill = spill.clone();
            async move { spill.write_async(full.as_bytes(), "txt").await }
        })
        .await;
        assert!(out.contains("Warning: truncated output"));
        assert!(out.contains("[Full output: "));
    }

    #[hegel::test(test_cases = 100)]
    fn truncated_async_matches_sync_behavior(tc: hegel::TestCase) {
        let text = tc.draw(gs::text().max_size(400));
        let budget = tc.draw(gs::integers::<u64>().min_value(1).max_value(120));
        let fixed_path = PathBuf::from("/tmp/fixed-spill.txt");

        let sync_out = truncated(&text, budget, |_| Ok(fixed_path.clone()));
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let async_out = rt.block_on(truncated_async(&text, budget, |_| {
            let p = fixed_path.clone();
            async move { Ok(p) }
        }));
        assert_eq!(sync_out, async_out);
    }
}
