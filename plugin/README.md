# A-GIS for Claude Code

Lets Claude do spatial analysis on your files and draw maps you can put in a report. Ask, for
example: "Which of these addresses are in each delivery zone? Make a map."

## Install

**Not yet:** the npm packages it needs are not published. Until then, build the server from source:
see [With Claude Code](https://github.com/Reymai/a-gis#with-claude-code).

```
/plugin install a-gis --marketplace Reymai/a-gis
```

You need Claude Code 2.1.275 or later and [Node.js](https://nodejs.org) 18 or later, with `npm`, on your `PATH`. Claude Code does
not bring it. Without Node.js, use the binary from the
[releases](https://github.com/Reymai/a-gis/releases) and `claude mcp add` instead.

## What is inside

- **An MCP server, `agis`**, with six tools: `open`, `inspect`, `run`, `render`, `export` and `ops`.
  It reads GeoJSON, CSV and Shapefiles, reprojects, runs spatial operations and draws PNG and SVG
  maps.
- **A skill, `gis-method`**: how to work with spatial data without silent mistakes. Check the
  coordinate system and units first, check the result, and give the steps so that anyone can
  repeat them.
- **A subagent, `gis-auditor`**, which reviews a finished analysis when you ask for it.

## What it runs, reads and sends

- Installing the plugin downloads the packages `@a-gis/cli` and one `@a-gis/...` binary for your
  platform from the npm registry, at the versions pinned in `package-lock.json`. No install scripts
  run.
- The server is that native binary. It runs on your computer, reads and writes files only inside
  the folder you started Claude Code in, and never overwrites a file unless told to. It does not
  start in your home folder.
- The server makes no network connections. Claude sees the summaries, sample rows and map images
  that the tools return, as with any tool.

Source and issues: https://github.com/Reymai/a-gis. MIT licence.
