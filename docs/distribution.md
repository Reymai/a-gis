# Distribution and packaging

Decided in December 2026. Tracked in #25 (distribution stage, after stage 3 #11). Nothing here is
built yet: it all wraps the stage 3 MCP server.

## Goal

A-GIS ships as an MCP server plus a plugin for Claude Code and Claude Desktop: native, fast, and
with no paid code signing at the start. Performance is a marketing lever, so the native build
stays the primary one, and every published benchmark says which build it comes from.

## Decisions

### 1. Claude Code plugin, right after the stage 3 MCP server (#20)

- The plugin is the MCP server plus a GIS methodology skill. The skill tells the agent to check
  the CRS and units before any metric operation, to refuse buffers in degrees, to watch for
  resolution and scale mismatches, and to attach a reproducible pipeline (the stage 2 pipeline
  JSON, rerunnable with `agis run`) to every result.
- Optional: an auditor subagent that reviews an analysis before the map is shown.
- No `bin/` folder at the plugin root: claude.ai and Cowork refuse such plugins.
- Goal: a listing in the Claude plugin directory. The directory no longer accepts standalone MCPB
  extensions; a local server has to ship inside a plugin.

A local stdio server in a plugin runs in Claude Code and in Cowork sessions on the user's machine,
not on claude.ai (web). Reaching claude.ai needs the remote server of stage 5 (#14).

### 2. Platforms

| Platform | Signing | Channels | Claude clients |
|---|---|---|---|
| Windows | Free through SignPath Foundation (#24); unsigned until accepted | GitHub Releases, npm, cargo | Claude Code, Claude Desktop |
| macOS | None for now; Apple Developer Program ($99/year) later, if the project takes off | Homebrew formula (#23), npm, cargo | Claude Code, Claude Desktop (pointed at the installed binary in `claude_desktop_config.json`) |
| Linux | Not needed | Static musl build (#21) on GitHub Releases, npm, cargo | Claude Code only: there is no official Claude Desktop for Linux |

SignPath Foundation conditions that bind the whole repository: an OSI-approved licence without
commercial dual licensing for all components, no proprietary components, binaries built from
source in CI, manual approval of each release, an existing release and some reputation before
onboarding, a code signing policy page, and MFA for every team member. The certificate names
SignPath Foundation as the publisher. Details in #24.

### 3. Claude Code gets native binaries from npm (#22)

One npm package per platform with `os` and `cpu` fields, pulled in as `optionalDependencies` of
the main package (the esbuild / Biome pattern), and wired into the plugin's MCP server config.
Claude Code installs a plugin's npm dependencies itself, with `--ignore-scripts`, so the packages
must work without a `postinstall` step, and the plugin needs `package.json` plus a lockfile that
pins every platform package. `.mcp.json` has no per-platform command, so a small launcher picks
the installed binary.

Alternative to compare in the spike (#19): a plugin's `mcpServers` can point at a `.mcpb` bundle
that carries all platform binaries.

### 4. WASM: not now

Kept as a possible no-signing fallback for a one-click macOS `.mcpb`. Expected cost: compute about
1.2-2× slower, awkward multithreading, cold start of tens of ms instead of a few. If we ever build
it, benchmark it against the native build and publish both numbers.

## Assumptions still to verify

Spike #19 lists what was confirmed from official docs on 14.12.2026 and what still needs a test on
a Mac and a Windows machine: how Claude Desktop treats native binaries in a `.mcpb` (Gatekeeper
quarantine after a browser download, SmartScreen), whether npm- and Homebrew-installed binaries are
free of the quarantine flag, and the SignPath questions.

## Conflicts with the current code and CI

Found while folding this plan in. Each is assigned to an issue.

| What | Where | Why it conflicts | Issue |
|---|---|---|---|
| Release profile optimises for size (`opt-level = "z"`) | `Cargo.toml` | The native build is meant to be the fast one. Measure `opt-level = 3` against the 10 MB limit and the benchmarks before the first release | #21 |
| `publish = false` for the whole workspace | `Cargo.toml` | `cargo install a-gis` needs the crates on crates.io (`a-gis` and the `agis-*` names were free on 14.12.2026) | #21 |
| The `agis` binary does not link `agis-mcp` | `crates/agis-cli` | The plugin, Homebrew and npm all start one binary; it needs an `agis mcp` subcommand (stage 3) | #11 |
| CI builds host targets only, with no release workflow | `.github/workflows/ci.yml` | No musl, Intel macOS or ARM Linux builds; the size check measures the glibc build, not what ships. GitHub's macOS runners often fail to start (December 2026), so macOS release builds may need cross-compiling | #21 |
| musl's allocator is slow under many threads | stage 2 spatial join (4 threads, `tokio` multithreaded runtime) | The static Linux build could lose the speed we market; benchmark it, maybe switch to `mimalloc` | #21 |
| Stage 5 keeps a commercial licence as a hypothesis | #14 | SignPath Foundation forbids commercial dual licensing; a proprietary cloud server must be a separate project | #14, #24 |
| `deny.toml` allows CC0-1.0 (`crs-definitions`) | `deny.toml` | CC0 is not OSI-approved; ask SignPath whether a public-domain data crate counts | #19, #24 |
| Launch plans a one-command install on Windows | #12 | v0.1 Windows binaries will be unsigned (SignPath wants an existing release first), so SmartScreen will warn | #12, #24 |
