//! Publishes the two files consumed by the packaged root reader.

use std::{
    fs::{self, File, OpenOptions, Permissions},
    io::{self, Write},
    path::Path,
};

use heiko_luau_plugins_host::client_bundle::Bundle;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Output {
    Archive,
    Digest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Lock,
    StageDirectory,
    Create(Output),
    Write(Output),
    Flush(Output),
    SaveArchive,
    FlushBackup,
    Replace(Output),
}

pub(super) fn publish(output: &Path, bundle: &Bundle) -> Result<(), String> {
    publish_with(output, bundle, |_| Ok(()))
}

/// Serializes CLI writers in one output directory. A reported replacement
/// failure restores the previous archive if the filesystem still permits
/// rollback. The digest is still the previous one in that case. Readers
/// validate both files and can reject a mismatched pair during replacement
/// or if the process stops between the two renames.
fn publish_with(
    output: &Path,
    bundle: &Bundle,
    mut before: impl FnMut(Step) -> io::Result<()>,
) -> Result<(), String> {
    let digest = output.with_extension("sha256");
    if digest == output {
        return Err(
            "choose an archive name distinct from its .sha256 file".into()
        );
    }
    let directory = output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let lock_path = directory.join(".heiko-client-pack.lock");
    let _lock = at(
        &lock_path,
        (|| {
            before(Step::Lock)?;
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(&lock_path)?;
            file.lock()?;
            Ok(file)
        })(),
    )?;

    let archive_permissions = at(output, permissions(output))?;
    let digest_permissions = at(&digest, permissions(&digest))?;
    let staged = at(
        directory,
        before(Step::StageDirectory).and_then(|()| {
            tempfile::Builder::new()
                .prefix(".heiko-client-pack-")
                .tempdir_in(directory)
        }),
    )?;
    let next_archive = staged.path().join("archive");
    let next_digest = staged.path().join("digest");
    let previous = staged.path().join("previous");

    at(
        output,
        write_staged(
            &next_archive,
            &bundle.bytes,
            archive_permissions.clone(),
            Output::Archive,
            &mut before,
        ),
    )?;
    at(
        &digest,
        write_staged(
            &next_digest,
            format!("{}\n", bundle.digest).as_bytes(),
            digest_permissions,
            Output::Digest,
            &mut before,
        ),
    )?;

    if let Some(permissions) = &archive_permissions {
        let backup = at(
            output,
            before(Step::SaveArchive).and_then(|()| {
                let mut old = File::open(output)?;
                let mut backup = File::create_new(&previous)?;
                io::copy(&mut old, &mut backup)?;
                backup.set_permissions(permissions.clone())?;
                Ok(backup)
            }),
        )?;
        at(
            output,
            before(Step::FlushBackup).and_then(|()| backup.sync_all()),
        )?;
    }

    at(
        output,
        before(Step::Replace(Output::Archive))
            .and_then(|()| fs::rename(&next_archive, output)),
    )?;
    if let Err(problem) = before(Step::Replace(Output::Digest))
        .and_then(|()| fs::rename(&next_digest, &digest))
    {
        let rollback = if archive_permissions.is_some() {
            fs::rename(&previous, output)
        } else {
            fs::remove_file(output)
        };
        if let Err(error) = rollback {
            let preserved = staged.keep();
            return Err(format!(
                "{}: {problem}. Could not restore {} ({error}). Recovery files are in {}",
                digest.display(),
                output.display(),
                preserved.display(),
            ));
        }
        return at(&digest, Err(problem));
    }
    Ok(())
}

fn permissions(path: &Path) -> io::Result<Option<Permissions>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(Some(metadata.permissions())),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the output must be a regular file",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn write_staged(
    path: &Path,
    bytes: &[u8],
    permissions: Option<Permissions>,
    output: Output,
    before: &mut impl FnMut(Step) -> io::Result<()>,
) -> io::Result<()> {
    before(Step::Create(output))?;
    let mut file = File::create_new(path)?;
    before(Step::Write(output))?;
    file.write_all(bytes)?;
    if let Some(permissions) = permissions {
        file.set_permissions(permissions)?;
    }
    before(Step::Flush(output))?;
    file.sync_all()
}

fn at<T>(path: &Path, result: io::Result<T>) -> Result<T, String> {
    result.map_err(|error| format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use heiko_luau_plugins_host::{
        client_bundle::{pack, standalone_contracts},
        runtime::{Files, PLUGIN},
    };
    use heiko_ui_rune::{
        RuneScreenRunner,
        RuneShellState,
        shell::packaged_root::read_archive,
    };

    use super::*;

    fn layout(marker: &str) -> Bundle {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("src")).unwrap();
        fs::write(
            dir.path().join("heiko.toml"),
            r#"
name = "heiko-default-root"
version = "0.1.0"
description = "Package publication fixture"
[client]
api = 1
"#,
        )
        .unwrap();
        fs::write(
            dir.path().join("src/client.luau"),
            format!(
                "local ui = require('heiko').ui; return ui.root {{id='window', render=function() return ui.text({marker:?}) end}}"
            ),
        ).unwrap();
        let files = Files::read(dir.path(), PLUGIN).unwrap();
        let pins = standalone_contracts(&files).unwrap();
        pack(&files, &pins, &[], &[]).unwrap()
    }

    fn boot(path: &Path, expected: &Bundle, marker: &str) {
        assert_eq!(fs::read(path).unwrap(), expected.bytes);
        assert_eq!(
            fs::read_to_string(path.with_extension("sha256")).unwrap(),
            format!("{}\n", expected.digest)
        );
        let archive = read_archive(path).unwrap();
        let viewport = (960.0, 600.0);
        let mut state = RuneShellState::new_workspace(viewport.0);
        state.window_size = viewport;
        state.install_default_luau_root(&archive).unwrap();
        let screen = RuneScreenRunner::new(state, viewport);
        assert!(
            screen
                .elements()
                .iter()
                .any(|entry| entry.text.as_deref() == Some(marker))
        );
    }

    #[test]
    fn client_pack_publication_preserves_the_old_pair_at_each_failure_step() {
        let first = layout("First layout");
        let second = layout("Second layout");
        for existing in [false, true] {
            let mut steps = vec![
                Step::Lock,
                Step::StageDirectory,
                Step::Create(Output::Archive),
                Step::Write(Output::Archive),
                Step::Flush(Output::Archive),
                Step::Create(Output::Digest),
                Step::Write(Output::Digest),
                Step::Flush(Output::Digest),
                Step::Replace(Output::Archive),
                Step::Replace(Output::Digest),
            ];
            if existing {
                steps.extend([Step::SaveArchive, Step::FlushBackup]);
            }
            for failed in steps {
                let directory = tempfile::tempdir().unwrap();
                let output = directory.path().join("current.bundle");
                let sibling = directory.path().join("unrelated.txt");
                fs::write(&sibling, "leave this file here").unwrap();
                if existing {
                    publish(&output, &first).unwrap();
                }

                let mut reached = false;
                let problem = publish_with(&output, &second, |step| {
                    if step == failed {
                        reached = true;
                        return Err(io::Error::other(format!(
                            "injected {failed:?}"
                        )));
                    }
                    Ok(())
                })
                .unwrap_err();
                assert!(reached && problem.contains("injected"), "{problem}");
                if existing {
                    boot(&output, &first, "First layout");
                } else {
                    assert!(!output.exists());
                    assert!(!output.with_extension("sha256").exists());
                }
                assert_eq!(
                    fs::read_to_string(&sibling).unwrap(),
                    "leave this file here"
                );
                assert!(fs::read_dir(directory.path()).unwrap().all(|entry| {
                    !entry
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .starts_with(".heiko-client-pack-")
                }));

                publish(&output, &second).unwrap();
                boot(&output, &second, "Second layout");
                publish(&output, &first).unwrap();
                boot(&output, &first, "First layout");
                fs::write(
                    output.with_extension("sha256"),
                    format!("{}\n", second.digest),
                )
                .unwrap();
                assert!(
                    read_archive(&output)
                        .unwrap_err()
                        .contains("digest does not match")
                );
            }
        }
    }

    #[test]
    fn client_pack_publication_serializes_competing_writers() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("current.bundle");
        let first = layout("First layout");
        let second = layout("Second layout");
        std::thread::scope(|scope| {
            let one = scope.spawn(|| publish(&path, &first).unwrap());
            let two = scope.spawn(|| publish(&path, &second).unwrap());
            one.join().unwrap();
            two.join().unwrap();
        });
        let archive = read_archive(&path).unwrap();
        assert!(
            [&first, &second]
                .iter()
                .any(|bundle| bundle.digest == archive.digest())
        );
    }
}
