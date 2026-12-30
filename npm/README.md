# A-GIS

A lightweight headless GIS engine for AI agents: an MCP server and a CLI in one native binary.
It reads GeoJSON, CSV and Shapefiles, reprojects, runs spatial operations and draws maps, without
QGIS or GDAL.

```sh
npx @a-gis/cli open data.geojson
npx @a-gis/cli --help
```

As an MCP server for Claude Code (it reads and writes files only inside `--root`):

```sh
claude mcp add agis -- npx -y @a-gis/cli mcp --root /path/to/your/data
```

npm installs only the binary of your platform: macOS (arm64, x64), Linux (arm64, x64, any
distribution) or Windows (x64). There is no install script and no download outside npm.

Documentation, source and issues: https://github.com/Reymai/a-gis. MIT licence; the licences of
what the binary includes are in the platform package.
