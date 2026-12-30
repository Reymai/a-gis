# Third-party notices

The `agis` binary includes the following work under licences other than A-GIS's MIT licence.
Ship this file and the `licenses/` folder with every binary (release archives, npm and Homebrew
packages, the plugin).

Every Rust crate linked into the default build is under a permissive licence (MIT, Apache-2.0,
BSD, Zlib, Unicode, CC0); `cargo deny check licenses` lists them, and `docs/stack.md` names the
main ones. Release archives carry their licence texts in `THIRD-PARTY-LICENSES.txt`, made by
`tools/third_party_licenses.py`, and those of the Rust standard library in
`RUST-STD-COPYRIGHT.html`.

## rmcp (MCP server SDK)

`rmcp` 3.13.0, https://github.com/modelcontextprotocol/rust-sdk, is licensed under the Apache
License, Version 2.0; the full text, as rmcp ships it, is in `licenses/Apache-2.0-rmcp.txt`.
rmcp ships no NOTICE file of its own and names no copyright holder beyond its contributors
(the Model Context Protocol project). A-GIS uses it unmodified.

## Noto Sans (map font)

The map renderer embeds Noto Sans Regular, subset to Latin, Greek and Cyrillic
(`crates/agis-render/fonts/NotoSans-Regular.ttf`, made by `tools/subset_font.sh`).

Copyright 2022 The Noto Project Authors (https://github.com/notofonts/latin-greek-cyrillic).
Licensed under the SIL Open Font License, Version 1.1; the full text is in
`licenses/OFL-1.1-NotoSans.txt` (and `crates/agis-render/fonts/OFL.txt`). "Noto" is a reserved
font name of the original; the subset is distributed only embedded in the binary, not as a
font file.

## Viridis colour map

The `viridis` palette samples the viridis colour map by Stéfan van der Walt and Nathaniel Smith
(matplotlib), released under CC0.

## mimalloc and musl (static Linux build only)

The Linux binaries link the `mimalloc` allocator, https://github.com/microsoft/mimalloc (MIT,
Copyright (c) Microsoft Corporation, Daan Leijen), and the musl C library, https://musl.libc.org
(MIT, Copyright © 2005-2020 Rich Felker, et al.; full text in `licenses/MIT-musl.txt`).
