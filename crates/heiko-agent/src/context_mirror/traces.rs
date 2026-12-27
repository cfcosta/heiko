use std::{io, path::PathBuf};

use heiko_ai::message::Message;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use uuid::Uuid;

pub(super) const PAGE: usize = 8192;

/// A recursive inference can publish a readable trace, without a workspace
/// or authority to edit the parent's transcript.
#[derive(Clone)]
pub struct TraceWriter(PathBuf);

impl TraceWriter {
    pub(super) fn new(dir: PathBuf) -> Self {
        Self(dir)
    }

    fn path(&self, id: Uuid) -> PathBuf {
        self.0.join(format!("{id}.md"))
    }

    pub async fn write(
        &self,
        id: Uuid,
        messages: &[Message],
    ) -> io::Result<()> {
        let mut text = String::from("# Inference trace\n");
        for message in messages {
            super::render_message(&mut text, message);
        }
        heiko_ai::files::write_private_async(&self.path(id), text.as_bytes())
            .await
    }

    pub(super) async fn read(
        &self,
        id: Uuid,
        offset: usize,
    ) -> Result<(String, Option<usize>), String> {
        let mut file = tokio::fs::File::open(self.path(id))
            .await
            .map_err(|_| format!("no trace {id} in this session"))?;
        let start = offset as u64;
        let length = file.metadata().await.map_err(|e| e.to_string())?.len();
        if start > length {
            return Err("offset beyond the end of the trace".into());
        }
        file.seek(io::SeekFrom::Start(start))
            .await
            .map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        file.take(PAGE as u64)
            .read_to_end(&mut bytes)
            .await
            .map_err(|e| e.to_string())?;
        if let Err(error) = std::str::from_utf8(&bytes) {
            if error.error_len().is_some() {
                return Err(
                    "read offset must be a UTF-8 boundary in this trace".into(),
                );
            }
            bytes.truncate(error.valid_up_to());
        }
        let next = offset + bytes.len();
        let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
        Ok((text, ((next as u64) < length).then_some(next)))
    }
}
