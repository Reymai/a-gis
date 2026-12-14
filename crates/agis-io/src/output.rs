//! Writing files on behalf of an agent (issue #3): only inside an allowed directory when one
//! is set, never over an existing file unless asked, and all files of a dataset or none.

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

/// Writes several files as one dataset (a Shapefile is up to five). Every path is checked
/// before anything is written; each file goes to a temporary name first and is renamed into
/// place, so a failure never leaves a half-written file under the final name.
/// Returns the total number of bytes written.
pub(crate) fn write_files(files: &[(PathBuf, Vec<u8>)], policy: &WritePolicy) -> Result<u64> {
    let targets = files
        .iter()
        .map(|(p, _)| check(p, policy))
        .collect::<Result<Vec<_>>>()?;
    let mut total = 0;
    for ((path, bytes), target) in files.iter().zip(&targets) {
        let mut tmp = target.clone().into_os_string();
        tmp.push(".agis-tmp");
        let tmp = PathBuf::from(tmp);
        std::fs::write(&tmp, bytes).map_err(|e| write_err(path, e.to_string()))?;
        std::fs::rename(&tmp, target).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            write_err(path, e.to_string())
        })?;
        total += bytes.len() as u64;
    }
    Ok(total)
}
