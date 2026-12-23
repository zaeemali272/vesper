# Security Policy

Vesper is a privacy-first browser, so security reports are taken
seriously — especially anything touching the CEF sandbox, the
loopback IPC server (per-session token, Host/Origin checks), profile
isolation, the adblock/privacy engine, or the extension installer.

## Reporting a vulnerability

Please do **not** open a public issue for a security vulnerability.

Use GitHub's private vulnerability reporting for this repository
(Security tab → "Report a vulnerability") if it is enabled. If it is
not available, contact the maintainer privately and include:

- What the issue is and where it lives (file/function if known)
- Steps to reproduce, and the impact you believe it has
- Your Vesper version/commit and platform (Linux Wayland/X11, Windows)

You should get an acknowledgement within a few days. Please give the
maintainer a reasonable window to fix the issue before disclosing it
publicly.

## Supported versions

Vesper is pre-1.0 and moving fast; only the latest `main` is
supported. Please reproduce against current `main` before reporting.
