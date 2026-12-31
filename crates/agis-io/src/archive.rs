//! Zipped Shapefiles, read in memory with limits (issue #3).
//!
//! Nothing from an archive is ever written to disk, so entry names cannot escape a directory
//! (zip-slip). Names with `..`, absolute paths or drive letters still refuse the whole archive:
//! such an archive is malformed or hostile. Sizes are checked from the headers before reading
//! and again while reading, since headers can lie (zip bombs).

use agis_core::{Error, Result};
use std::io::Read;
use std::path::Path;

/// Limits for reading input, plain files and archives alike. The defaults suit the data an
/// agent should load in one go; the parsed layer takes a few times more memory than the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadLimits {
    /// Bytes read for one dataset in total: a file with its sidecars, or the uncompressed
    /// content of an archive.
    pub max_bytes: u64,
    /// Entries in an archive, directories included.
    pub max_entries: usize,
    /// Uncompressed / compressed size of one archive entry, checked for entries over 1 MiB.
    pub max_ratio: u64,
}

/// Default of [`ReadLimits::max_bytes`]: 256 MiB.
pub const DEFAULT_MAX_BYTES: u64 = 256 << 20;

impl Default for ReadLimits {
    fn default() -> Self {
        Self {
            max_bytes: DEFAULT_MAX_BYTES,
            max_entries: 10_000,
            max_ratio: 200,
        }
    }
}

/// How to raise the size limit, for error messages.
const RAISE: &str = "raise `max_bytes` (CLI: --max-mb) if the data is meant to be this large";

/// Opens a file to read. With `allowed_dir`, only when it really is inside that directory:
/// symbolic links are followed first, and the file they lead to is the one opened.
fn open_to_read(path: &Path, allowed_dir: Option<&Path>) -> Result<std::fs::File> {
    let read_err = |e: std::io::Error| Error::Read {
        path: path.display().to_string(),
        message: e.to_string(),
    };
    let Some(dir) = allowed_dir else {
        return std::fs::File::open(path).map_err(read_err);
    };
    let allowed = dir.canonicalize().map_err(|e| {
        Error::Refused(format!(
            "the allowed directory `{}` is not readable: {e}",
            dir.display()
        ))
    })?;
    let real = path.canonicalize().map_err(read_err)?;
    if !real.starts_with(&allowed) {
        return Err(Error::Refused(format!(
            "`{}` leads outside the allowed directory `{}`, so the dataset is not read; put a \
             copy of the file there instead of the symbolic link, or remove the link",
            path.display(),
            dir.display()
        )));
    }
    std::fs::File::open(&real).map_err(read_err)
}

/// Reads a plain file within `budget` bytes, which it decreases. Never reads more than one
/// byte past the budget, whatever the file claims to be (`/dev/zero` included).
pub(crate) fn read_capped(
    path: &Path,
    budget: &mut u64,
    limits: ReadLimits,
    allowed_dir: Option<&Path>,
) -> Result<Vec<u8>> {
    let read_err = |e: std::io::Error| Error::Read {
        path: path.display().to_string(),
        message: e.to_string(),
    };
    let too_big = || {
        Error::Refused(format!(
            "`{}`: the data is larger than the limit of {} bytes; {RAISE}",
            path.display(),
            limits.max_bytes
        ))
    };
    let file = open_to_read(path, allowed_dir)?;
    if file.metadata().map_err(read_err)?.len() > *budget {
        return Err(too_big());
    }
    let mut bytes = vec![];
    file.take(*budget + 1)
        .read_to_end(&mut bytes)
        .map_err(read_err)?;
    let got = bytes.len() as u64;
    if got > *budget {
        return Err(too_big());
    }
    *budget -= got;
    Ok(bytes)
}

/// The files of one Shapefile, read from an archive.
#[derive(Debug, Default)]
pub(crate) struct ShapefileParts {
    /// Name of the `.shp` entry, without extension.
    pub stem: String,
    pub shp: Vec<u8>,
    pub shx: Option<Vec<u8>>,
    pub dbf: Option<Vec<u8>>,
    pub prj: Option<Vec<u8>>,
    pub cpg: Option<Vec<u8>>,
}

const RATIO_CHECK_FROM: u64 = 1 << 20;

fn refused(path: &Path, why: String) -> Error {
    Error::Refused(format!("zip archive `{}`: {why}", path.display()))
}

/// True for entry names that could point outside the directory they were extracted to.
fn unsafe_name(name: &str) -> bool {
    let n = name.replace('\\', "/");
    n.starts_with('/')
        || n.contains('\0')
        || n.as_bytes().get(1) == Some(&b':')
        || n.split('/').any(|part| part == "..")
}

/// Reads the Shapefile `inner` (a path inside the archive, or `None` for the only one).
pub(crate) fn read_shapefile(
    path: &Path,
    inner: Option<&str>,
    limits: ReadLimits,
    allowed_dir: Option<&Path>,
) -> Result<ShapefileParts> {
    let file = open_to_read(path, allowed_dir)?;
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(file)).map_err(|e| Error::Read {
        path: path.display().to_string(),
        message: format!("not a readable zip archive ({e})"),
    })?;
    if zip.len() > limits.max_entries {
        return Err(refused(
            path,
            format!(
                "{} entries, more than the limit of {}",
                zip.len(),
                limits.max_entries
            ),
        ));
    }

    // Check every header first: names, declared sizes and ratios.
    let mut names = Vec::with_capacity(zip.len());
    let mut declared_total: u64 = 0;
    for i in 0..zip.len() {
        let entry = zip.by_index_raw(i).map_err(|e| Error::Read {
            path: path.display().to_string(),
            message: format!("entry {i}: {e}"),
        })?;
        let name = entry
            .name()
            .map_err(|e| Error::Read {
                path: path.display().to_string(),
                message: format!("entry {i} has an unreadable name ({e})"),
            })?
            .to_string();
        if unsafe_name(&name) {
            return Err(refused(
                path,
                format!("entry `{name}` has an unsafe path (`..`, absolute or a drive letter)"),
            ));
        }
        let (size, packed) = (entry.size(), entry.compressed_size());
        declared_total = declared_total.saturating_add(size);
        if size > RATIO_CHECK_FROM && size / packed.max(1) > limits.max_ratio {
            return Err(refused(
                path,
                format!(
                    "entry `{name}` expands {}× ({packed} → {size} bytes), more than the limit \
                     of {}×; this looks like a zip bomb",
                    size / packed.max(1),
                    limits.max_ratio
                ),
            ));
        }
        if !entry.is_dir() {
            names.push(name);
        }
    }
    if declared_total > limits.max_bytes {
        return Err(refused(
            path,
            format!(
                "{declared_total} bytes uncompressed, more than the limit of {}; {RAISE}",
                limits.max_bytes
            ),
        ));
    }

    let ext_of = |n: &str| {
        Path::new(n)
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
    };
    let shps: Vec<&String> = names
        .iter()
        .filter(|n| ext_of(n).as_deref() == Some("shp"))
        .collect();
    let shp_name = match inner {
        Some(want) => {
            let want = want.trim_start_matches('/');
            shps.iter()
                .find(|n| n.eq_ignore_ascii_case(want))
                .copied()
                .ok_or_else(|| Error::Read {
                    path: path.display().to_string(),
                    message: format!(
                        "no Shapefile `{want}` in the archive; it holds: {}",
                        list(&shps)
                    ),
                })?
        }
        None => match shps.as_slice() {
            [one] => *one,
            [] => {
                return Err(Error::Read {
                    path: path.display().to_string(),
                    message: format!(
                        "the archive holds no .shp file; it holds: {}",
                        list(&names.iter().collect::<Vec<_>>())
                    ),
                });
            }
            many => {
                return Err(Error::Read {
                    path: path.display().to_string(),
                    message: format!(
                        "the archive holds {} Shapefiles: {}; open one as `{}/<name>.shp`",
                        many.len(),
                        list(many),
                        path.display()
                    ),
                });
            }
        },
    }
    .clone();
    let stem = &shp_name[..shp_name.len() - 4];

    let mut parts = ShapefileParts {
        stem: Path::new(stem)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("layer")
            .to_string(),
        ..Default::default()
    };
    let mut budget = limits.max_bytes;
    for name in &names {
        let Some(ext) = ext_of(name) else { continue };
        if !name[..name.len() - ext.len() - 1].eq_ignore_ascii_case(stem) {
            continue;
        }
        let slot = match ext.as_str() {
            "shp" => &mut parts.shp,
            "shx" => parts.shx.insert(vec![]),
            "dbf" => parts.dbf.insert(vec![]),
            "prj" => parts.prj.insert(vec![]),
            "cpg" => parts.cpg.insert(vec![]),
            _ => continue,
        };
        let entry = zip.by_name(name).map_err(|e| Error::Read {
            path: path.display().to_string(),
            message: format!("entry `{name}`: {e}"),
        })?;
        let declared = entry.size();
        // Read at most one byte past the declared size and the remaining budget:
        // a header that understates the size is caught here.
        let cap = declared.min(budget);
        entry
            .take(cap + 1)
            .read_to_end(slot)
            .map_err(|e| Error::Read {
                path: path.display().to_string(),
                message: format!("entry `{name}`: {e}"),
            })?;
        let got = slot.len() as u64;
        if got > cap {
            return Err(refused(
                path,
                format!(
                    "entry `{name}` is larger than its header says or than the limit of {} \
                     bytes; {RAISE}",
                    limits.max_bytes
                ),
            ));
        }
        budget -= got;
    }
    Ok(parts)
}

fn list(names: &[&String]) -> String {
    const MAX: usize = 20;
    let mut s = names
        .iter()
        .take(MAX)
        .map(|n| n.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    if names.len() > MAX {
        s.push_str(&format!(" and {} more", names.len() - MAX));
    }
    if s.is_empty() { "nothing".into() } else { s }
}

#[cfg(test)]
mod tests {
    use super::unsafe_name;

    #[cfg(unix)]
    #[test]
    fn endless_input_stops_one_byte_past_the_budget() {
        use super::{ReadLimits, read_capped};
        let limits = ReadLimits {
            max_bytes: 1 << 20,
            ..Default::default()
        };
        let mut budget = limits.max_bytes;
        let err = read_capped(std::path::Path::new("/dev/zero"), &mut budget, limits, None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("larger than the limit"), "{err}");
    }

    #[test]
    fn unsafe_names() {
        for bad in [
            "../evil.shp",
            "a/../../evil.shp",
            "/etc/passwd",
            "\\windows\\x.shp",
            "C:\\x.shp",
            "c:/x.shp",
            "a\\..\\b.shp",
        ] {
            assert!(unsafe_name(bad), "{bad}");
        }
        for ok in ["a.shp", "data/a.shp", "a..b.shp", "dir/..a.shp"] {
            assert!(!unsafe_name(ok), "{ok}");
        }
    }
}
