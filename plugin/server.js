"use strict";
// Starts the A-GIS MCP server on the project folder. The `a-gis` package holds the native binary;
// Claude Code installs it from package-lock.json together with the plugin.

let agis;
try {
  agis = require("a-gis");
} catch {
  console.error("A-GIS: its npm packages are missing. Claude Code installs them when `npm` is on " +
    "the PATH: install Node.js, then reinstall the plugin.");
  process.exit(1);
}
agis.run(["mcp", "--root", process.env.CLAUDE_PROJECT_DIR || process.cwd()]);
