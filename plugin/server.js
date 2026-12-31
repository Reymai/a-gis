"use strict";
// Starts the A-GIS MCP server on the project folder. The `@a-gis/cli` package holds the native binary;
// Claude Code installs it from package-lock.json together with the plugin.

const { realpathSync } = require("node:fs");
const { homedir } = require("node:os");
const { isAbsolute, relative, resolve } = require("node:path");

/** The path without links; the path itself when it does not exist, as HOME in some containers. */
function real(path) {
  try {
    return realpathSync(path);
  } catch {
    return resolve(path);
  }
}

const root = process.env.CLAUDE_PROJECT_DIR || process.cwd();
// The server may read and write everything under its root: never the home folder or one above it.
const toHome = relative(real(root), real(homedir()));
if (!toHome.startsWith("..") && !isAbsolute(toHome)) {
  console.error(`A-GIS does not work on ${root}, because your whole home folder is inside. ` +
    "Start Claude Code in the folder with your data.");
  process.exit(1);
}

let agis;
try {
  agis = require("@a-gis/cli");
} catch {
  console.error("A-GIS: its npm packages are missing. Claude Code installs them when `npm` is on " +
    "the PATH: install Node.js, then reinstall the plugin. If the plugin's version is 0.0.0, the " +
    "packages are not published yet: see https://github.com/Reymai/a-gis#with-claude-code");
  process.exit(1);
}
agis.run(["mcp", "--root", root]);
