# Security policy

## Supported versions

Only the latest release gets security fixes. MindVault is early software
(v0.0.x); please update before reporting.

## Reporting a vulnerability

Please do **not** open a public issue for a security problem. Use GitHub's
private vulnerability reporting for this repository
(Security tab → Report a vulnerability), or contact the maintainer
[@JaberChowdhury](https://github.com/JaberChowdhury) privately.

Include: MindVault version, OS, what an attacker can do, and the smallest
reproduction you have. You should get an acknowledgement within a week.
Fixes ship in a patch release; credit is given unless you ask otherwise.

## Scope notes

- Notes are plain files in your vault; MindVault has no account or cloud.
- The plugin runtime is sandboxed and permission-gated, and the MCP server
  is off by default per vault with tiered permissions — bugs that escape
  those gates are in scope and taken seriously.
- Release binaries are currently unsigned; every release publishes
  `SHA256SUMS` so downloads can be verified (see README).
