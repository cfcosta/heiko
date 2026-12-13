use heiko_ui_client::release::chunks::{Chunk, ChunkAnswer, ChunkRequest};
use heiko_ui_plugin::client_services::INSTALLED_PRINCIPAL;

use super::{Caller, Head, Registry, read_head, verify_archive};

impl Registry {
    /// Reads the exact published archive for the authenticated pairing. A
    /// native publication shares its public archive with paired devices.
    pub async fn read_client_chunk(
        &self,
        caller: Caller,
        request: ChunkRequest,
    ) -> ChunkAnswer {
        let registry = self.clone();
        tokio::task::spawn_blocking(move || {
            registry.read_chunk(&caller, &request)
        })
        .await
        .unwrap_or(ChunkAnswer::Unavailable)
    }

    fn read_chunk(
        &self,
        caller: &Caller,
        request: &ChunkRequest,
    ) -> ChunkAnswer {
        let policy = self.0.client_service_policy.read().expect("not poisoned");
        if caller.package != request.package
            || caller.principal.is_empty()
            || caller.principal == INSTALLED_PRINCIPAL
        {
            return ChunkAnswer::Denied;
        }
        let state = self.0.state.read().expect("not poisoned");
        if state.disabled.contains(caller.package.as_str()) {
            return ChunkAnswer::Denied;
        }

        let dir = self.publication_dir();
        let approved = super::authorize(caller, &policy).is_ok();
        let Ok(Some(Head::Published(head))) = read_head(&dir, &caller.host)
        else {
            return if approved {
                ChunkAnswer::Unavailable
            } else {
                ChunkAnswer::Denied
            };
        };
        if !approved && head.publisher != INSTALLED_PRINCIPAL {
            return ChunkAnswer::Denied;
        }
        if request.generation != head.generation
            || request.package != head.package
            || request.digest != head.digest
        {
            return ChunkAnswer::Unavailable;
        }
        let range = match request.checked_range(head.bytes) {
            Ok(range) => range,
            Err(error) => return error,
        };
        let mut cache = self.0.client_archive.lock().expect("not poisoned");
        if cache
            .as_ref()
            .is_none_or(|archive| archive.digest() != head.digest)
        {
            let Ok(archive) = verify_archive(&dir, &head) else {
                return ChunkAnswer::Unavailable;
            };
            *cache = Some(archive);
        }
        let archive = cache.as_ref().expect("a matching verified archive");
        if archive.as_bytes().len() as u64 != head.bytes
            || archive.metadata().package != head.package
            || archive.metadata().api != head.api
        {
            return ChunkAnswer::Unavailable;
        }
        match read_head(&dir, &caller.host) {
            Ok(Some(Head::Published(current))) if current == head => {
                ChunkAnswer::Ready {
                    chunk: Chunk {
                        total: head.bytes,
                        offset: request.offset,
                        bytes: archive.as_bytes()[range].to_vec(),
                    },
                }
            }
            _ => ChunkAnswer::Unavailable,
        }
    }
}
