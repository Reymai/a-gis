# A-GIS

A lightweight headless GIS engine for AI agents: one binary, `agis`, with an MCP server and a CLI.

    agis --version
    agis open data.geojson
    agis --help

Serve a data folder to Claude Code (the server reads and writes files only inside `--root`):

    claude mcp add agis -- /absolute/path/to/agis mcp --root /path/to/your/data

macOS: the binary is not signed with an Apple certificate, so Gatekeeper blocks it when the
archive was downloaded with a browser. If you trust this download, clear the flag:

    xattr -d com.apple.quarantine agis

Windows: the binary is not signed yet, so SmartScreen may warn.

Check where the archive was built (needs the GitHub CLI):

    gh attestation verify ARCHIVE --repo Reymai/a-gis

Documentation, source and issues: https://github.com/Reymai/a-gis

A-GIS is under the MIT licence (`LICENSE`). Licences of what the binary includes: `NOTICE.md`,
`licenses/`, `THIRD-PARTY-LICENSES.txt` (Rust crates) and `RUST-STD-COPYRIGHT.html` (the Rust
standard library).
