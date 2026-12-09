# Security Policy

## Supported Versions

Security fixes are applied to the latest `0.5.x` release line:

| Version | Supported |
| ------- | --------- |
| `0.5.x` | Yes       |
| `< 0.5` | No        |

## Reporting a Vulnerability

Please report suspected security vulnerabilities privately using GitHub Security Advisories:

- **Private report:** <https://github.com/OscarGE11/dax/security/advisories/new>

Do **not** open a public GitHub issue for an undisclosed vulnerability.

When reporting, include:
- Affected daX version, OS, and architecture
- Clear reproduction steps or a minimal proof of concept
- Expected impact and any suggested remediation

### Response Expectations

daX is a solo-maintained open-source project. Reports are handled on a best-effort basis:
- **Initial acknowledgement:** typically within 3–7 days
- **Triage & fix:** prioritized by severity and maintainer availability
- **Disclosure:** coordinated after a patched release is published

## Scope

Security issues in the following areas are in scope:

- **Terminal emulation:** VT/ANSI sequence parsing, paste-jacking protections (DEC Bracketed Paste Mode and control-sequence stripping), clipboard isolation (no OSC 52), shell discovery/hook scripts, and local-only Git inspection.
- **Markdown viewer:** read-only rendering, local path validation, relative link/image resolution, and single-instance IPC forwarding.
- **Release integrity:** build provenance attestations, `SHA256SUMS.txt` checksums, CycloneDX SBOM generation, and CI/release pipeline security.

Commands intentionally executed by the user inside their own shell session are out of scope.
