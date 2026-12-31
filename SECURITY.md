# Security policy

## Report a vulnerability

Please do not open a public issue. Use
[private vulnerability reporting](https://github.com/Reymai/a-gis/security/advisories/new) on GitHub, and
include the version (`agis --version`), the input or the MCP call, and what happens.

One person maintains A-GIS. You will get an answer, but there is no fixed response time.

## Supported versions

Only the latest release gets fixes.

## What counts

A-GIS opens files that it cannot trust, on behalf of an agent that can be misled. These are
vulnerabilities:

- the MCP server reads or writes a file outside `--root`;
- a file is overwritten without `overwrite`;
- an input file runs code, or takes far more memory or time than its size explains;
- the server makes a network connection.

The text inside a data file, such as a field value, reaches the agent as part of the answer. A-GIS does not
filter it, so treat data from strangers as you would treat a web page the agent reads.
