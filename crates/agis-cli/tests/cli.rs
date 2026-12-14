//! CLI smoke tests.

use std::process::Command;

/// `testdata/<rel>` at the workspace root.
fn path(rel: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata")
        .join(rel)
}

fn agis() -> Command {
    Command::new(env!("CARGO_BIN_EXE_agis"))
}

#[test]
fn ops_lists_operations() {
    let out = agis().arg("ops").output().unwrap();
    assert!(out.status.success());
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .contains("spatial_join")
    );
}

#[test]
#[ignore = "stage 1"]
fn open_prints_layer_summary() {
    let out = agis()
        .args(["open", path("riga/apkaimes_lks92.shp").to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
