# Signing: Windows Authenticode + Linux GPG

**Current state: releases are unsigned.** Windows shows a SmartScreen
warning ("Windows protected your PC" → *More info → Run anyway*);
Linux packages are verified only by the release `SHA256SUMS`. Nothing
below is active until the listed secrets/vars are configured — the
release workflow's signing steps are gated on their presence and are
skipped (unsigned release, exactly as before) when they are absent.
When signing *is* configured, a signing failure fails the job: CI
never silently ships unsigned after signing was asked for.

Prices/eligibility checked 2026-12-26; re-check before buying.

## Windows options, cheapest first

### 1. SignPath Foundation — free for open source (try this first)

[SignPath Foundation](https://signpath.org/) signs qualifying
open-source projects for **$0**: OSI-approved license (MindVault is
MIT), public repo, automated build from that repo, no proprietary
components, MFA for team members. The certificate names
**SignPath Foundation** as publisher (not you), each release needs
manual approval on their side, and they ask for the attribution line
"Free code signing provided by SignPath.io, certificate by SignPath
Foundation" in the README/download page. SmartScreen reputation
accrues to that certificate over time/downloads, like any OV cert.

Integration note: SignPath signs artifacts submitted from CI through
their GitHub Action / API rather than via a local `signtool` key, so
wiring it means adding their submit-and-download step around the
Windows payload + installer (replacing the Azure/signtool steps in
`release.yml`). That step is deliberately **not** pre-wired: it needs
the Foundation's project approval + API token first, and faking the
shape of it untested would be worse than adding it once approved.

### 2. Azure Artifact Signing (formerly Trusted Signing) — $9.99/month

Microsoft's managed cloud signing: **Basic $9.99/month** (5,000
signatures, $0.005 per extra), Premium $99.99/month (100,000).
No token/HSM to manage; signs from CI. Source:
[Microsoft's Artifact Signing page](https://azure.microsoft.com/en-gb/products/artifact-signing)
(pricing unchanged by the Trusted Signing → Artifact Signing rename).

**Eligibility is the catch:** publicly-trusted certificates go to
*individuals only in the US and Canada*, and to organisations in the
US, Canada, EU, UK, Australia, New Zealand, Japan, South Korea,
Singapore, Switzerland, Norway and Israel. An individual maintainer
outside those regions cannot use it today — that is why option 1 or 3
exists. Identity validation can take days.

This route **is** pre-wired in `release.yml`
(`azure/artifact-signing-action@v2`, OIDC login). To activate, create
the Azure account + certificate profile, grant the CI identity the
"Artifact Signing Certificate Profile Signer" role, then set:

| Kind | Name | Value |
|---|---|---|
| Secret | `AZURE_CLIENT_ID` | Entra app (federated credential for this repo) |
| Secret | `AZURE_TENANT_ID` | Azure tenant |
| Secret | `AZURE_SUBSCRIPTION_ID` | Azure subscription |
| Var | `AZURE_SIGNING_ENDPOINT` | e.g. `https://eus.codesigning.azure.net/` (account region) |
| Var | `AZURE_SIGNING_ACCOUNT` | Artifact Signing account name |
| Var | `AZURE_SIGNING_PROFILE` | Certificate profile name |

Action reference: https://github.com/Azure/artifact-signing-action

### 3. OV/EV certificate from a CA — ~$129–$1,272/year

One-year list prices checked Dec 2026 (before key storage unless
noted): SSL.com OV **$129/yr** (EV $349; plus YubiKey ~$379 or their
eSigner cloud from ~$180/yr), Sectigo OV $715/yr direct (~$345 via
resellers), DigiCert OV $696/yr with your own token/HSM, $840 with
their token, $996 with KeyLocker cloud signing (EV $972–$1,272).
Sources: [code-signing price comparison](https://my-ssl.com/learn/code-signing-certificate-price),
[2026 vendor comparison](https://www.softforja.com/blog/best-code-signing-software/).

Reality checks: since Mar 2026 publicly-trusted code-signing
certificates are valid at most **460 days** (effectively annual
renewal); the private key must live on a hardware token or cloud
HSM (no plain `.pfx` file for new certs); and EV no longer buys
instant SmartScreen reputation (same build-up as OV since 2024), so
EV is hard to justify for a desktop app. Cloud-HSM variants
(eSigner/KeyLocker) are the CI-friendly form of this option.

Pre-wired fallback in `release.yml`: `signtool` with a PFX, for a
certificate that *can* be exported. Set secrets
`WINDOWS_SIGNTOOL_PFX_BASE64` (base64 of the `.pfx`) and
`WINDOWS_SIGNTOOL_PFX_PASSWORD`. Skipped automatically when Azure
signing is configured. The PFX is decoded to the runner temp dir,
used with SHA-256 + RFC 3161 timestamping, verified with
`Get-AuthenticodeSignature`, and deleted.

### 4. Microsoft Store (MSIX) — free, different channel

Store-distributed MSIX packages are signed by Microsoft at no cert
cost, but that is a different distribution + update model from
GitHub Releases / the in-app update pill, so it is not wired here.

## What gets signed (Windows)

The three payload binaries (`markdown-editor.exe`, `mindvault.exe`,
`mindvault-mcp.exe`) **before** packaging — so the `.zip`, the
installer payload and the archive the update pill downloads all carry
the same signed binaries — and then the `*-setup.exe` installer
itself. Signature validity is verified in CI before packaging
proceeds. The update flow itself is unchanged: `update.json` +
`SHA256SUMS` verification works the same signed or unsigned.

## Linux: GPG signature over SHA256SUMS — free

Linux has no SmartScreen equivalent; the trust anchor is the
checksum file. The workflow can publish a detached armored signature
`SHA256SUMS.asc` next to it. To activate:

1. Generate a dedicated release key (offline machine preferred):
   `gpg --quick-generate-key "MindVault Releases <you@example.com>" ed25519 sign never`
2. Publish the public key + fingerprint (README, website, keyserver)
   so users can verify against something other than the release page.
3. Set secrets `GPG_PRIVATE_KEY` (armored private key export) and,
   if the key has one, `GPG_PASSPHRASE`.

Publish then signs `SHA256SUMS`, verifies its own signature, and
uploads `SHA256SUMS.asc`; re-run recovery re-signs after merging
checksums (or deletes a stale `.asc` if GPG was de-configured).
Users verify with:

```sh
gpg --verify SHA256SUMS.asc SHA256SUMS
sha256sum --check SHA256SUMS --ignore-missing
```

Not covered: `.deb`/`.rpm` repository signing (there is no apt/dnf
repo; packages install from the downloaded file) and AppImage
signing. `SHA256SUMS` (+ `.asc`) covers every asset uniformly.

## Recommendation

Apply to SignPath Foundation first ($0, fits an MIT project built in
public CI). If refused or the publisher-name/manual-approval terms
don't fit, the cheapest self-named route is SSL.com OV + eSigner
(~$129 + ~$180/yr) unless Azure eligibility applies, in which case
Artifact Signing Basic ($9.99/month, already wired) is simplest.
Until one of those lands, releases stay honestly unsigned with
`SHA256SUMS` verification, and the docs say so.
