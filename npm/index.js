"use strict";
// Finds the native `agis` binary of this platform and runs it. The binary comes from one of the
// @a-gis/* packages, which npm picks by `os` and `cpu`; there is no install script.

const { accessSync, constants } = require("node:fs");

const PLATFORMS = ["darwin-arm64", "darwin-x64", "linux-arm64", "linux-x64", "win32-x64"];

/** Absolute path of the binary; throws an error that says what to do when there is none. */
function binaryPath() {
  const platform = `${process.platform}-${process.arch}`;
  if (!PLATFORMS.includes(platform)) {
    throw new Error(`A-GIS has no binary for ${platform} (only ${PLATFORMS.join(", ")}). ` +
      "Build it from source: https://github.com/Reymai/a-gis");
  }
  const file = process.platform === "win32" ? "agis.exe" : "agis";
  let binary;
  try {
    binary = require.resolve(`@a-gis/${platform}/${file}`);
  } catch {
    throw new Error(`The package @a-gis/${platform} is not installed. ` +
      "Install @a-gis/cli again, without --omit=optional.");
  }
  // Checked here because a failed execve kills Node instead of throwing.
  try {
    accessSync(binary, constants.X_OK);
  } catch (error) {
    throw new Error(`Cannot start ${binary}: ${error.message}`);
  }
  return binary;
}

/** Runs `agis` with these arguments in place of this process, or as a child where it must. */
function run(args) {
  let binary;
  try {
    binary = binaryPath();
  } catch (error) {
    console.error(error.message);
    process.exit(1);
  }
  // Node 22.15+, not on Windows: no Node process stays behind.
  if (process.platform !== "win32" && typeof process.execve === "function") {
    process.execve(binary, [binary, ...args], process.env);
  }
  const child = require("node:child_process").spawn(binary, args, { stdio: "inherit" });
  for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) {
    process.on(signal, () => child.kill(signal));
  }
  child.on("error", (error) => {
    console.error(`Cannot start ${binary}: ${error.message}`);
    process.exit(1);
  });
  child.on("exit", (code, signal) => {
    if (signal) {
      process.removeAllListeners(signal);
      process.kill(process.pid, signal);
    } else {
      process.exit(code);
    }
  });
}

module.exports = { binaryPath, run };
