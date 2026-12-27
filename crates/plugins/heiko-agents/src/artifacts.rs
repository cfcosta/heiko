//! A large event becomes a session artifact. Only its recipient gets
//! the grant needed to read the rest of the event.

use std::{io::Cursor, path::Path};

use heiko_artifacts::{Bytes, Quotas};
use heiko_tools::artifact_grant::{ArtifactGrant, ArtifactMetadata};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::event::INLINE_DATA;

/// How much of the data the message keeps, ahead of the reference, so
/// the agent sees what it is before it reads it.
pub const HEAD: usize = 1024;

/// What the message holds in place of `data`, once it is kept as
/// `artifact`: the reference, its size, and the data's first
/// [`HEAD`] bytes.
pub fn reference(artifact: &ArtifactMetadata, data: &str) -> Value {
    let cut = data.floor_char_boundary(HEAD);
    json!({
        "artifact": artifact.id,
        "size_bytes": artifact.size_bytes,
        "read_with": "artifact_read",
        "head": &data[..cut],
    })
}

/// Whether `data` is too large for its event's message.
pub fn too_large(data: &Value) -> bool {
    data.to_string().len() > INLINE_DATA
}

/// Keeps `data` as an artifact in this session, granted to the run
/// `run` as heiko-tools' record (what `artifact_read` reads grants from),
/// written by `grant`. What its message holds instead.
pub async fn keep<F, Fut>(
    dir: &Path,
    run: &str,
    data: &Value,
    grant: F,
) -> Result<Value, String>
where
    F: FnOnce(ArtifactGrant) -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<()>>,
{
    let text = data.to_string();
    let bytes = text.clone().into_bytes();
    let dir = dir.to_owned();
    let published = tokio::task::spawn_blocking(move || {
        let store = Bytes::new(&dir, Quotas::default())?;
        store.publish_leased_reader(
            Cursor::new(bytes),
            &CancellationToken::new(),
        )
    })
    .await
    .map_err(|error| format!("cannot keep the data: {error}"))?
    .map_err(|error| format!("cannot keep the data: {error}"))?;
    let (artifact, _lease) = published;
    let metadata = ArtifactMetadata {
        id: artifact.id().to_owned(),
        digest: artifact.digest().to_owned(),
        size_bytes: artifact.size_bytes(),
    };
    let record = ArtifactGrant {
        artifact: metadata.clone(),
        owner_run_id: run.to_owned(),
        source: "heiko-agents event".to_owned(),
        source_complete: Some(true),
    };
    grant(record)
        .await
        .map_err(|error| format!("cannot grant the data: {error:#}"))?;
    Ok(reference(&metadata, &text))
}
