#!/usr/bin/env node
process.argv.splice(2, 0, "mcp");
require("./cli.cjs");
