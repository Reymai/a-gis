//! Paths to the shared test data, for the tests of every crate.

use std::path::PathBuf;

/// `testdata/<rel>` at the workspace root.
pub fn path(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata")
        .join(rel)
}
