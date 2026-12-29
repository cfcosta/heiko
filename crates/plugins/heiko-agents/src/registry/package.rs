//! An immutable Luau package advances from source through compilation and
//! tests. The content address and the exact bytes travel together. Only a
//! tested package may be written, and writing it never makes it live.

use std::sync::Arc;

use anyhow::{Context, ensure};
use heiko_ui_plugin::{
    agents::authored::{Entry, Files},
    luau::CompiledPackage,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use super::{Registry, Rejection, TestResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Revision([u8; 32]);

impl Revision {
    pub(super) fn key(self) -> String {
        hex::encode(self.0)
    }
}

struct Archive {
    revision: Revision,
    bytes: Vec<u8>,
}

impl Archive {
    fn new(bytes: Vec<u8>) -> Self {
        Self {
            revision: Revision(Sha256::digest(&bytes).into()),
            bytes,
        }
    }
}

pub(super) struct Package<S> {
    archive: Archive,
    pub stage: S,
}

pub(super) struct Passed<D> {
    pub declared: D,
    pub code: Arc<dyn CompiledPackage>,
    pub tests: Vec<TestResult>,
}

impl<S> Package<S> {
    pub(super) fn revision(&self) -> Revision {
        self.archive.revision
    }
}

impl<E: Entry> Package<Files<E>> {
    pub(super) fn new(source: Files<E>) -> anyhow::Result<Self> {
        Ok(Self {
            archive: Archive::new(serde_json::to_vec(&source)?),
            stage: source,
        })
    }

    pub(super) async fn open(
        registry: &Registry,
        revision: Revision,
    ) -> anyhow::Result<Self> {
        let bytes = tokio::fs::read(registry.file(revision))
            .await
            .context("cannot read the installed agent package")?;
        let archive = Archive::new(bytes);
        ensure!(
            archive.revision == revision,
            "installed agent package changed"
        );
        let stage = serde_json::from_slice(&archive.bytes)?;
        Ok(Self { archive, stage })
    }

    pub(super) async fn compile(
        self,
        registry: &Registry,
    ) -> Result<Package<Arc<dyn CompiledPackage>>, Rejection> {
        let reject = self.revision().reject();
        let luau = registry
            .0
            .luau
            .get()
            .ok_or_else(|| reject("no Luau runtime bound".into()))?;
        let code = luau.compile(self.stage.into()).await.map_err(reject)?;
        Ok(Package {
            archive: self.archive,
            stage: code,
        })
    }
}

impl Revision {
    pub(super) fn reject(self) -> impl Fn(String) -> Rejection + Copy {
        move |error| Rejection {
            revision: self,
            summary: "Rejected package".into(),
            tests: vec![],
            error,
        }
    }
}

impl Package<Arc<dyn CompiledPackage>> {
    pub(super) async fn test<D>(
        self,
        declared: D,
    ) -> Result<Package<Passed<D>>, Rejection> {
        let entry = self.stage.entry();
        let tests = self.stage.run_tests(entry, CancellationToken::new()).await;
        let failed = tests.iter().filter(|test| !test.passed).count();
        if failed != 0 {
            return Err(Rejection {
                revision: self.revision(),
                summary: entry.to_owned(),
                tests,
                error: match failed {
                    1 => "1 test fails".into(),
                    n => format!("{n} tests fail"),
                },
            });
        }
        Ok(Package {
            archive: self.archive,
            stage: Passed {
                declared,
                code: self.stage,
                tests,
            },
        })
    }
}

impl<D> Package<Passed<D>> {
    pub(super) async fn save(
        &self,
        registry: &Registry,
    ) -> std::io::Result<()> {
        heiko_ai::files::write_private_async(
            &registry.file(self.revision()),
            &self.archive.bytes,
        )
        .await
    }
}
