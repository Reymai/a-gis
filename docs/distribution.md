# Distribution and packaging

Decided in December 2026. Tracked in #25 (distribution stage, after stage 3 #11). Built so far: the
release binaries, the npm packages (`tools/build_npm.py`) and the Claude Code plugin (`plugin/`).
Nothing is published to npm or the plugin directory yet. Homebrew is not built.

## Goal

A-GIS ships as an MCP server plus a plugin for Claude Code and Claude Desktop: native, fast, and
with no paid code signing at the start. Performance is a marketing lever, so the native build
stays the primary one, and every published benchmark says which build it comes from.

## Decisions

### 1. Claude Code plugin, right after the stage 3 MCP server (#20)

- The plugin is the MCP server plus a GIS methodology skill. The skill tells the agent to check
  the CRS and units before any metric operation, never to give distances in degrees, to watch for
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

The alternative, `mcpServers` pointing at a `.mcpb` bundle, was compared in the spike and lost: see
the results below.

### 4. WASM: not now

Kept as a possible no-signing fallback for a one-click macOS `.mcpb`. Expected cost: compute about
1.2-2× slower, awkward multithreading, cold start of tens of ms instead of a few. If we ever build
it, benchmark it against the native build and publish both numbers.

## Release binaries

A tag `vX.Y.Z` (equal to the version in `Cargo.toml`) builds five targets: Linux x86_64 and arm64
(static musl), macOS arm64 and x86_64, Windows x86_64 (static C runtime). Each binary must stay
under 10 MB and pass `tools/smoke_test.sh` on its own platform (macOS arm64: see below); the Linux
ones also run in clean Alpine and Debian containers. The test suite runs on every target except
macOS arm64 (cross-built; `ci.yml` covers it). The archives carry the binary, a README, LICENSE,
NOTICE.md and the licence texts of every linked crate and the Rust standard library. The workflow
attaches `SHA256SUMS` and a build provenance attestation (`gh attestation verify FILE --repo
Reymai/a-gis`) and leaves a **draft** release: publishing it is a person's click. A tag with a
hyphen (`v0.1.0-rc1`) becomes a pre-release, and a tag on a commit that is not on `main` is refused.
A weekly run catches a binary that outgrew the limit.

Sizes on 30.12.2026: Windows 9.60 MB, Linux x86_64 9.41 MB, macOS x86_64 7.93 MB, Linux arm64
7.54 MB (limit 10,485,760 bytes).

To release: bump `version` in `Cargo.toml` (and `Cargo.lock`) and in the install command of `README.md`,
give the version its section and date in `CHANGELOG.md`, merge, tag the merge commit. The macOS
arm64 binary is cross-built on an Intel runner, because arm64 runners often do not start; the
`macos-arm64` job tests it when one does. If that job has not run, download the archive on an Apple
Silicon Mac and run `tools/smoke_test.sh path/to/agis` before publishing the draft.

## npm packages and the plugin

The release workflow also packs the five archives into six npm packages: `@a-gis/cli` (a small
Node launcher) and one `@a-gis/<platform>` package per binary, picked by npm through `os` and `cpu`. It
installs them on Linux (x86_64 and arm64), Windows and Intel macOS with `tools/test_npm.sh`, and
attaches them to the draft release together with `plugin-package-lock.json`, the plugin's lockfile
with the hashes of exactly these files. macOS arm64 is not covered by that test.

The plugin lives in `plugin/`, and `.claude-plugin/marketplace.json` makes this repository a
marketplace. `plugin/` has no `package-lock.json` yet, because the packages it would name are not on
npm. Until it does, the plugin installs but its server does not start.

Publishing is done by a person, once the draft release is checked:

1. Download the `a-gis-*.tgz` files from the release and publish **these files**, never a new pack
   of the sources, or the hashes in the lockfile will not match: first the five platform packages,
   then `a-gis-cli-X.Y.Z.tgz`, each with `npm publish FILE.tgz --access public`. Publish as a
   member of the npm organisation `a-gis`, which owns the scope. A pre-release version also needs `--tag next`.
2. Run `tools/pin_plugin.py plugin-package-lock.json` with that file of the release, delete the
   "not yet" notes in `README.md` and `plugin/README.md`, and merge the change. From then on `/plugin install a-gis --marketplace Reymai/a-gis` works.

Do not bump the versions in `plugin/` with the one in `Cargo.toml`. Claude Code serves `plugin/` from
`main`, and skips the packages when `package.json` and the lockfile disagree. So the plugin stays at
the last published version (0.0.0: none yet) until step 2 moves it, and CI checks that its files agree.

The main package is not called `a-gis`, because npm
[refuses](https://blog.npmjs.org/post/168978377570/new-package-moniker-rules) a new name that differs from
an existing one (`agis`) only in punctuation. Scoped names are exempt.

The first publish has to be by hand: npm's trusted publishing (from GitHub Actions, without a
token) is set per package, and the package has to exist first. The plugin's icon is
`plugin/.claude-plugin/icon.png`, drawn from `docs/assets/icon.svg`.

A wrong hash in the lockfile does not stop the installation: npm skips an optional package that
fails its check, and the server then says that `@a-gis/<platform>` is not installed.

## Spike results (#19, 30.12.2026)

Tested on macOS 27.0.1 (Apple M1) with Claude Code 2.1.294, and on Linux with Claude Code 2.1.358.

| Assumption | Result |
|---|---|
| The linker signs `aarch64-apple-darwin` binaries ad hoc | Held, also after `strip = true` |
| A `lipo` universal binary runs without signing again | Partly: it runs, but an x86_64 half without a signature fails `codesign --verify --strict` until `codesign -f -s -`. The x86_64 half was a C program, not Rust. We ship two separate binaries instead |
| A binary installed by `npm i` has no quarantine flag | Held, even when the downloaded `.tgz` has the flag |
| A binary installed by a Homebrew formula has no quarantine flag | Held (own tap, `/opt/homebrew`, archive from `file://`). Homebrew 7 ignores taps that are not trusted; installing by the full name `user/tap/formula` added the trust |
| Gatekeeper blocks a quarantined unsigned binary | Held: a dialog, and the process is killed. An archive downloaded in a browser is therefore not an install path for macOS; `spctl --assess` rejects the binary with or without the flag, so it proves nothing |
| Claude Code installs only the matching npm platform package | Held on Linux, from a git marketplace and a local registry: one platform package, 8.8 MB in the plugin cache, server connected. `file:` dependencies are skipped, so a test needs a registry; a marketplace given as a local path gets no install |
| `node` is on the `PATH` of Claude Code users | **Not guaranteed.** The native installer does not bring it. Without it the server does not start (`ENOENT`), and without `npm` the packages are not installed |
| The Node launcher adds a few ms | **Did not hold:** `agis --version` takes about 28 ms instead of 2 ms on Linux, 38 ms instead of 4 ms on the Mac (a hello-world binary). Once per session, and still under the 50 ms target |
| `mcpServers` can point at a `.mcpb` | Works in Claude Code, without `node`. But the directory's [checklist](https://claude.com/docs/plugins/pre-submission-checklist.md) blocks a bundle fetched from a URL, and holds one inside the plugin for a reviewer; files over 5 MiB stop validation, and one platform is already 3.8 MB compressed |

**Layout chosen for the plugin (#20): npm platform packages.** The directory holds a plugin with a
lockfile for a reviewer too, but nothing blocks it. Its README has to name Node.js as a requirement
and give the Homebrew or archive route for people without it.

Not tested: a `.mcpb` downloaded with a browser and installed in Claude Desktop (macOS and Windows,
quarantine and SmartScreen), a Homebrew binary started from `claude_desktop_config.json`, Cowork,
Homebrew on an Intel Mac, and the SignPath questions. Only the Homebrew and `claude_desktop_config.json` test
matters for v0.1, because standalone `.mcpb` bundles are not a channel.

## Conflicts with the current code and CI

Found while folding this plan in. Each is assigned to an issue; the ones marked done are settled.

| What | Where | Why it conflicts | Issue |
|---|---|---|---|
| Release profile optimises for size (`opt-level = "z"`) | `Cargo.toml` | Done: `z` stays. `3` gives 12.3 MB, over the limit; numbers in `docs/stack.md` | #21 |
| `publish = false` for the whole workspace | `Cargo.toml` | `cargo install a-gis` needs the crates on crates.io (`a-gis` and the `agis-*` crate names were free on 30.12.2026). `agis-io/build.rs` reads the workspace `Cargo.lock`, which a published crate does not have | #21 |
| The `agis` binary does not link `agis-mcp` | `crates/agis-cli` | Done in stage 3: `agis mcp` | #11 |
| CI builds host targets only, with no release workflow | `.github/workflows/` | Done: `release.yml`, and the size check and benchmark in `ci.yml` measure the musl build | #21 |
| musl's allocator is slow under many threads | stage 2 spatial join (4 threads) | Done: it was about 6× slower, so the musl build uses `mimalloc` | #21 |
| Stage 5 keeps a commercial licence as a hypothesis | #14 | SignPath Foundation forbids commercial dual licensing; a proprietary cloud server must be a separate project | #14, #24 |
| `deny.toml` allows CC0-1.0 (`crs-definitions`) | `deny.toml` | CC0 is not OSI-approved; ask SignPath whether a public-domain data crate counts | #19, #24 |
| Launch plans a one-command install on Windows | #12 | v0.1 Windows binaries will be unsigned (SignPath wants an existing release first), so SmartScreen will warn | #12, #24 |
