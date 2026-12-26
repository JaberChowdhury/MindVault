# SignPath Foundation application — prepared, not submitted

Free code signing for open-source projects via
[SignPath Foundation](https://signpath.org/). Prepared 2026-12-26;
**do not submit until MD provides/confirms the personal details marked
TODO** and approves the exact text.

## Answers ready to paste

- **Project name:** MindVault
- **Repository:** https://github.com/JaberChowdhury/MindVault
- **License:** MIT (OSI-approved), public repo, no proprietary components
- **What it is:** A local-first markdown vault / note-taking desktop app
  written in Rust (GPUI/Bezel), aiming to be a better Obsidian. Notes are
  plain `.md` files; no account, no cloud.
- **Artifacts to sign:** Windows x86_64 payload executable(s) and the
  per-user `setup.exe` installer from the GitHub release workflow
  (`.github/workflows/release.yml`, builds from `main` only, automated
  CI build from this repo — no local/manual builds are released).
- **Release cadence:** patch releases as fixes land (v0.0.1–v0.0.8 in
  Dec 2026); each release manually approved by the maintainer.
- **Attribution:** README/download page will carry "Free code signing
  provided by SignPath.io, certificate by SignPath Foundation" once
  approved (see docs/signing.md).
- **MFA:** TODO — MD to confirm MFA is enabled on the GitHub account and
  provide the account email for the application.
- **Maintainer identity:** TODO — MD's full name / contact details as the
  form requires. Not filled in here on purpose.

## After approval

1. Add SignPath submit-and-download step around the Windows payload +
   installer in `release.yml` (deliberately not pre-wired; see
   docs/signing.md), gated so unsigned fallback stays explicit.
2. Add the attribution line to README + website download page.
3. Verify a signed release: SmartScreen publisher shows
   "SignPath Foundation", signature validates with `signtool verify`.
