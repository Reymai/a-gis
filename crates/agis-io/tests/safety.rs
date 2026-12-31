//! Issue #3: zip-slip and zip bombs when opening, and safe paths when exporting.

use agis_core::{Crs, Error};
use agis_io::{ExportOptions, OpenOptions, ReadLimits, WritePolicy};
use std::io::Write;
use std::path::{Path, PathBuf};
use zip::write::SimpleFileOptions;

fn path(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata")
        .join(rel)
}

/// Writes a zip with the given entries.
fn make_zip(dir: &Path, name: &str, entries: &[(&str, &[u8])]) -> PathBuf {
    let p = dir.join(name);
    let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (n, bytes) in entries {
        z.start_file(*n, opts).unwrap();
        z.write_all(bytes).unwrap();
    }
    z.finish().unwrap();
    p
}

/// The real neighbourhoods Shapefile, as (extension, bytes).
fn shapefile_parts() -> Vec<(&'static str, Vec<u8>)> {
    ["shp", "shx", "dbf", "prj", "cpg"]
        .into_iter()
        .map(|e| {
            (
                e,
                std::fs::read(path(&format!("riga/apkaimes_lks92.{e}"))).unwrap(),
            )
        })
        .collect()
}

fn refused(r: agis_core::Result<agis_io::Opened>) -> String {
    match r {
        Err(e @ Error::Refused(_)) => e.to_string(),
        Err(e) => panic!("expected a refusal, got: {e}"),
        Ok(_) => panic!("expected a refusal, but the archive opened"),
    }
}

#[test]
fn refuses_zip_slip_names() {
    let dir = tempfile::tempdir().unwrap();
    let parts = shapefile_parts();
    for (i, bad) in ["../evil", "/tmp/evil", "C:/evil", "a/../../evil"]
        .iter()
        .enumerate()
    {
        let entries: Vec<(String, &[u8])> = parts
            .iter()
            .map(|(e, b)| (format!("{bad}.{e}"), b.as_slice()))
            .collect();
        let refs: Vec<(&str, &[u8])> = entries.iter().map(|(n, b)| (n.as_str(), *b)).collect();
        let z = make_zip(dir.path(), &format!("slip{i}.zip"), &refs);
        let err = refused(agis_io::open_with(&z, &OpenOptions::default()));
        assert!(err.contains("unsafe path"), "{err}");
    }
    // Nothing was extracted anywhere.
    assert!(!dir.path().parent().unwrap().join("evil.shp").exists());
}

#[test]
fn refuses_zip_bombs() {
    let dir = tempfile::tempdir().unwrap();
    let zeros = vec![0u8; 8 << 20]; // 8 MiB of zeros deflate to about 8 KiB
    let z = make_zip(dir.path(), "bomb.zip", &[("bomb.shp", &zeros)]);
    let err = refused(agis_io::open_with(&z, &OpenOptions::default()));
    assert!(err.contains("zip bomb"), "{err}");
}

#[test]
fn refuses_archives_over_the_limits() {
    let dir = tempfile::tempdir().unwrap();
    let parts = shapefile_parts();
    let refs: Vec<(String, &[u8])> = parts
        .iter()
        .map(|(e, b)| (format!("a.{e}"), b.as_slice()))
        .collect();
    let refs: Vec<(&str, &[u8])> = refs.iter().map(|(n, b)| (n.as_str(), *b)).collect();
    let z = make_zip(dir.path(), "a.zip", &refs);
    // Fine with the defaults.
    assert_eq!(agis_io::open(&z).unwrap().features.len(), 58);

    let limited = |limits: ReadLimits| OpenOptions {
        limits,
        ..Default::default()
    };
    let err = refused(agis_io::open_with(
        &z,
        &limited(ReadLimits {
            max_entries: 4,
            ..Default::default()
        }),
    ));
    assert!(err.contains("5 entries"), "{err}");
    let err = refused(agis_io::open_with(
        &z,
        &limited(ReadLimits {
            max_bytes: 10_000,
            ..Default::default()
        }),
    ));
    assert!(err.contains("bytes uncompressed"), "{err}");
}

#[test]
fn picks_one_of_several_shapefiles() {
    let dir = tempfile::tempdir().unwrap();
    let parts = shapefile_parts();
    let mut entries: Vec<(String, &[u8])> = vec![];
    for stem in ["north/a", "south/b"] {
        for (e, b) in &parts {
            entries.push((format!("{stem}.{e}"), b.as_slice()));
        }
    }
    let refs: Vec<(&str, &[u8])> = entries.iter().map(|(n, b)| (n.as_str(), *b)).collect();
    let z = make_zip(dir.path(), "two.zip", &refs);
    let err = agis_io::open(&z).unwrap_err().to_string();
    assert!(
        err.contains("2 Shapefiles") && err.contains("north/a.shp") && err.contains("/<name>.shp"),
        "{err}"
    );
    let b = agis_io::open(&z.join("south/b.shp")).unwrap();
    assert_eq!(b.id, "b");
    assert_eq!(b.crs, Some(Crs::LKS92));
}

fn layer() -> agis_core::Layer {
    agis_io::open(&path("riga/depots_synthetic.csv")).unwrap()
}

#[test]
fn export_refuses_to_overwrite_unless_asked() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("depots.geojson");
    agis_io::export(&layer(), &out, None).unwrap();
    let err = agis_io::export(&layer(), &out, None).unwrap_err();
    assert!(matches!(err, Error::Refused(_)), "{err}");
    assert!(err.to_string().contains("overwrite"), "{err}");
    let opts = ExportOptions {
        policy: WritePolicy {
            overwrite: true,
            ..Default::default()
        },
        ..Default::default()
    };
    agis_io::export_with(&layer(), &out, &opts).unwrap();
    // No temporary files are left behind.
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn shapefile_export_checks_every_file_first() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("depots.dbf"), b"keep me").unwrap();
    let err = agis_io::export(&layer(), &dir.path().join("depots.shp"), None).unwrap_err();
    assert!(err.to_string().contains("depots.dbf"), "{err}");
    assert!(!dir.path().join("depots.shp").exists());
    assert_eq!(
        std::fs::read(dir.path().join("depots.dbf")).unwrap(),
        b"keep me"
    );
}

#[test]
fn export_stays_inside_the_allowed_directory() {
    let root = tempfile::tempdir().unwrap();
    let allowed = root.path().join("work");
    std::fs::create_dir_all(allowed.join("sub")).unwrap();
    let opts = ExportOptions {
        policy: WritePolicy {
            overwrite: false,
            allowed_dir: Some(allowed.clone()),
        },
        ..Default::default()
    };
    for outside in [
        root.path().join("out.geojson"),
        allowed.join("../out.geojson"),
        allowed.join("sub/../../out.geojson"),
    ] {
        let err = agis_io::export_with(&layer(), &outside, &opts).unwrap_err();
        assert!(
            matches!(err, Error::Refused(_)) && err.to_string().contains("outside"),
            "{}: {err}",
            outside.display()
        );
    }
    assert!(!root.path().join("out.geojson").exists());
    agis_io::export_with(&layer(), &allowed.join("sub/../ok.geojson"), &opts).unwrap();
    assert!(allowed.join("ok.geojson").exists());
}

#[cfg(unix)]
#[test]
fn export_does_not_follow_symlinks() {
    let root = tempfile::tempdir().unwrap();
    let allowed = root.path().join("work");
    std::fs::create_dir(&allowed).unwrap();
    // A link inside the allowed directory to a file outside it.
    std::fs::write(root.path().join("secret.txt"), b"secret").unwrap();
    std::os::unix::fs::symlink(root.path().join("secret.txt"), allowed.join("out.geojson"))
        .unwrap();
    // And a linked directory leading outside.
    std::os::unix::fs::symlink(root.path(), allowed.join("up")).unwrap();
    let opts = ExportOptions {
        policy: WritePolicy {
            overwrite: true,
            allowed_dir: Some(allowed.clone()),
        },
        ..Default::default()
    };
    let err = agis_io::export_with(&layer(), &allowed.join("out.geojson"), &opts).unwrap_err();
    assert!(err.to_string().contains("symbolic link"), "{err}");
    let err = agis_io::export_with(&layer(), &allowed.join("up/x.geojson"), &opts).unwrap_err();
    assert!(err.to_string().contains("outside"), "{err}");
    assert_eq!(
        std::fs::read(root.path().join("secret.txt")).unwrap(),
        b"secret"
    );
}

#[test]
fn export_needs_an_existing_directory() {
    let dir = tempfile::tempdir().unwrap();
    let err = agis_io::export(&layer(), &dir.path().join("no/such/dir/x.geojson"), None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("does not exist"), "{err}");
}

#[test]
fn plain_files_are_read_within_the_limit() {
    let limited = |max_bytes| OpenOptions {
        limits: ReadLimits {
            max_bytes,
            ..Default::default()
        },
        ..Default::default()
    };
    // The .shp alone is 73.6 KB.
    let err = agis_io::open_with(&path("riga/apkaimes_lks92.shp"), &limited(50_000)).unwrap_err();
    assert!(
        matches!(err, Error::Refused(_)) && err.to_string().contains("--max-mb"),
        "{err}"
    );
    // The sidecars count too: 79.9 KB in all.
    assert!(agis_io::open_with(&path("riga/apkaimes_lks92.shp"), &limited(79_000)).is_err());
    assert!(agis_io::open_with(&path("riga/apkaimes_lks92.shp"), &limited(80_000)).is_ok());
    let err = agis_io::open_with(&path("riga/addresses_vzd.csv"), &limited(50_000)).unwrap_err();
    assert!(matches!(err, Error::Refused(_)), "{err}");
    let small = agis_io::open_with(&path("riga/depots_synthetic.csv"), &limited(50_000)).unwrap();
    assert_eq!(small.layer.features.len(), 3);
}

#[cfg(unix)]
#[test]
fn devices_are_not_opened() {
    let dir = tempfile::tempdir().unwrap();
    let link = dir.path().join("zero.geojson");
    std::os::unix::fs::symlink("/dev/zero", &link).unwrap();
    let err = agis_io::open(&link).unwrap_err().to_string();
    assert!(err.contains("not a regular file"), "{err}");
}

/// Every file of a dataset has to be inside the allowed directory, not only the named one.
#[cfg(unix)]
#[test]
fn reading_does_not_follow_links_out_of_the_allowed_directory() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let outside = dir.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    for (ext, bytes) in shapefile_parts() {
        std::fs::write(outside.join(format!("s.{ext}")), bytes).unwrap();
    }
    std::fs::write(outside.join("s.csv"), "x,y\n506000,312000\n").unwrap();
    std::fs::copy(path("riga/apkaimes_lks92.zip"), outside.join("s.zip")).unwrap();
    std::fs::copy(
        path("riga/delivery_zones_synthetic.geojson"),
        outside.join("s.geojson"),
    )
    .unwrap();

    // `linked` is a link to the file outside, the other files of the dataset are copies.
    let open = |files: &[&str], linked: &str, target: &Path, name: &str| {
        let work = tempfile::tempdir_in(dir.path()).unwrap();
        for ext in files.iter().filter(|e| **e != linked) {
            std::fs::copy(
                outside.join(format!("s.{}", ext.to_lowercase())),
                work.path().join(format!("a.{ext}")),
            )
            .unwrap();
        }
        symlink(target, work.path().join(format!("a.{linked}"))).unwrap();
        let opts = |allowed_dir| OpenOptions {
            allowed_dir,
            ..Default::default()
        };
        let p = work.path().join(name);
        // Without the limit, and with one that covers the target, links work.
        agis_io::open_with(&p, &opts(None)).unwrap();
        agis_io::open_with(&p, &opts(Some(dir.path().to_path_buf()))).unwrap();
        agis_io::open_with(&p, &opts(Some(work.path().to_path_buf())))
    };
    let shp = ["shp", "shx", "dbf", "prj", "cpg"];
    let mut cases: Vec<(Vec<&str>, &str, &str)> =
        shp.iter().map(|e| (shp.to_vec(), *e, "a.shp")).collect();
    cases.extend([
        (vec!["shp", "shx", "DBF"], "DBF", "a.shp"),
        (vec!["csv", "prj"], "prj", "a.csv"),
        (vec!["csv"], "csv", "a.csv"),
        (vec!["geojson"], "geojson", "a.geojson"),
        (vec!["zip"], "zip", "a.zip"),
        (vec!["zip"], "zip", "a.zip/apkaimes_lks92.shp"),
    ]);
    for (files, linked, name) in cases {
        let target = outside.join(format!("s.{}", linked.to_lowercase()));
        let err = open(&files, linked, &target, name).unwrap_err();
        let text = err.to_string();
        assert!(
            matches!(err, Error::Refused(_))
                // A file system that ignores case (macOS) finds `a.dbf` for `a.DBF`.
                && text
                    .to_lowercase()
                    .contains(&format!("a.{}`", linked.to_lowercase()))
                && text.contains("outside the allowed directory")
                // Where the link leads is not told.
                && !text.contains(target.to_str().unwrap()),
            "{linked} of {name}: {text}"
        );
        // A link to a link is followed to the end.
        let hop = dir.path().join("hop");
        symlink(&target, &hop).unwrap();
        assert!(open(&files, linked, &hop, name).is_err(), "{linked}");
        std::fs::remove_file(&hop).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn export_does_not_follow_a_link_at_the_temporary_name() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("victim.txt"), b"keep").unwrap();
    std::os::unix::fs::symlink(
        dir.path().join("victim.txt"),
        dir.path().join("out.geojson.agis-tmp"),
    )
    .unwrap();
    let err = agis_io::export(&layer(), &dir.path().join("out.geojson"), None).unwrap_err();
    assert!(err.to_string().contains("temporary file"), "{err}");
    assert_eq!(
        std::fs::read(dir.path().join("victim.txt")).unwrap(),
        b"keep"
    );
    assert!(!dir.path().join("out.geojson").exists());
}

#[test]
fn a_failed_shapefile_export_leaves_nothing_behind() {
    let dir = tempfile::tempdir().unwrap();
    // A directory where the .prj would go: everything is checked first, so nothing is written.
    std::fs::create_dir(dir.path().join("depots.prj")).unwrap();
    assert!(agis_io::export(&layer(), &dir.path().join("depots.shp"), None).is_err());
    let left: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(left, ["depots.prj"]);
}
