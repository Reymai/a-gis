//! Writing files on behalf of an agent (issue #3): only inside an allowed directory when one
//! is set, never over an existing file unless asked, and without leaving partial datasets.

use agis_core::{Error, Result};
use std::path::{Path, PathBuf};

/// Where and how `export` may write.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WritePolicy {
    /// Replace existing files. Off by default.
    pub overwrite: bool,
    /// When set, every file must end up inside this directory, after resolving `..` and
    /// symbolic links. The MCP server sets it to its working directory; the CLI leaves it
    /// unset, since there the user's own shell decides.
    pub allowed_dir: Option<PathBuf>,
}

fn write_err(path: &Path, message: impl Into<String>) -> Error {
    Error::Write {
        path: path.display().to_string(),
        message: message.into(),
    }
}

/// Checks that `path` may be written and returns it with its directory resolved.
fn check(path: &Path, policy: &WritePolicy) -> Result<PathBuf> {
    let name = path
        .file_name()
        .filter(|n| *n != "." && *n != "..")
        .ok_or_else(|| {
            write_err(
                path,
                "the path has no file name; give a file such as out.geojson",
            )
        })?;
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let dir = parent.canonicalize().map_err(|_| {
        write_err(
            path,
            format!(
                "the directory `{}` does not exist; create it first or pick another path",
                parent.display()
            ),
        )
    })?;
    let target = dir.join(name);
    if let Some(allowed) = &policy.allowed_dir {
        let allowed = allowed.canonicalize().map_err(|e| {
            write_err(
                path,
                format!("the allowed directory `{}`: {e}", allowed.display()),
            )
        })?;
        if !dir.starts_with(&allowed) {
            return Err(Error::Refused(format!(
                "`{}` is outside the allowed output directory `{}`; write inside it",
                path.display(),
                allowed.display()
            )));
        }
    }
    match std::fs::symlink_metadata(&target) {
        Ok(meta) if meta.file_type().is_symlink() => Err(Error::Refused(format!(
            "`{}` is a symbolic link; write to a regular path",
            path.display()
        ))),
        Ok(meta) if meta.is_dir() => Err(write_err(path, "it is a directory; give a file name")),
        Ok(_) if !policy.overwrite => Err(Error::Refused(format!(
            "`{}` already exists; pass overwrite (CLI: --overwrite) or choose another path",
            path.display()
        ))),
        _ => Ok(target),
    }
}

/// Writes several files as one dataset (a Shapefile is up to five).
///
/// Every path is checked before anything is written. Each file is first written under a
/// temporary name created exclusively (`create_new`, so a link planted at that name is not
/// followed), then moved into place. Without `overwrite` the move is a hard link, which fails if
/// the target appeared after the check, instead of a rename that would replace it. If a move
/// fails, the temporary files and the files this call created are removed; files replaced with
/// `overwrite` cannot be brought back.
/// `stale` names files of the dataset that this write does not produce, such as the `.prj` of
/// an earlier Shapefile when the new layer has no CRS: they are checked like the targets and
/// removed once the new files are in place, so the dataset is not read with an old sidecar.
/// Returns the total number of bytes written.
pub(crate) fn write_files(
    files: &[(PathBuf, Vec<u8>)],
    stale: &[PathBuf],
    policy: &WritePolicy,
) -> Result<u64> {
    use std::io::Write;
    let targets = files
        .iter()
        .map(|(p, _)| check(p, policy))
        .collect::<Result<Vec<_>>>()?;
    // Two outputs with the same file (a sidecar shared by two formats) would collide on their
    // temporary files with a misleading message.
    for (i, t) in targets.iter().enumerate() {
        if targets[..i].contains(t) {
            return Err(Error::Refused(format!(
                "two outputs write `{}`; give them different names",
                t.display()
            )));
        }
    }
    let mut old = vec![];
    for p in stale {
        let target = check(p, policy)?;
        if std::fs::symlink_metadata(&target).is_ok() {
            old.push((p, target));
        }
    }

    let mut tmps: Vec<PathBuf> = Vec::with_capacity(files.len());
    let cleanup = |paths: &[PathBuf]| {
        for p in paths {
            let _ = std::fs::remove_file(p);
        }
    };
    for ((path, bytes), target) in files.iter().zip(&targets) {
        let mut tmp = target.clone().into_os_string();
        tmp.push(".agis-tmp");
        let tmp = PathBuf::from(tmp);
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()));
        if let Err(e) = written {
            let err = if e.kind() == std::io::ErrorKind::AlreadyExists {
                Error::Refused(format!(
                    "the temporary file `{}` already exists (left by another writer?); remove \
                     it and try again",
                    tmp.display()
                ))
            } else {
                // Only remove the temporary file if this call created it.
                let _ = std::fs::remove_file(&tmp);
                write_err(path, e.to_string())
            };
            cleanup(&tmps);
            return Err(err);
        }
        tmps.push(tmp);
    }

    let mut placed: Vec<PathBuf> = vec![];
    for (i, ((path, _), target)) in files.iter().zip(&targets).enumerate() {
        let tmp = &tmps[i];
        let moved = if policy.overwrite {
            std::fs::rename(tmp, target).map_err(|e| write_err(path, e.to_string()))
        } else {
            match std::fs::hard_link(tmp, target) {
                Ok(()) => {
                    let _ = std::fs::remove_file(tmp);
                    Ok(())
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    Err(Error::Refused(format!(
                        "`{}` appeared while writing; pass overwrite (CLI: --overwrite) or \
                         choose another path",
                        path.display()
                    )))
                }
                // File systems without hard links: check again and rename.
                Err(_) if std::fs::symlink_metadata(target).is_ok() => Err(Error::Refused(
                    format!("`{}` appeared while writing", path.display()),
                )),
                Err(_) => std::fs::rename(tmp, target).map_err(|e| write_err(path, e.to_string())),
            }
        };
        if let Err(e) = moved {
            cleanup(&tmps[i..]);
            if !policy.overwrite {
                cleanup(&placed);
            }
            return Err(e);
        }
        placed.push(target.clone());
    }
    for (path, target) in old {
        std::fs::remove_file(&target).map_err(|e| {
            write_err(
                path,
                format!(
                    "the new files are written, but this old sidecar could not be removed: {e}"
                ),
            )
        })?;
    }
    Ok(files.iter().map(|(_, b)| b.len() as u64).sum())
}
