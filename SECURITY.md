# Security Policy

MukiraFlow can type and click on your computers, so security bugs are
treated as critical.

## Reporting a vulnerability

Do not open a public issue. Use GitHub's private vulnerability reporting
(**Security → Report a vulnerability**) on this repository. Include the
affected version, platform, and steps to reproduce.

## Current state (0.1.0, Milestone 1)

This release has **no network functionality**. It cannot send or receive
input, clipboard data or files, and it opens no listening ports. The threat
model and the planned controls are in
[`docs/SECURITY_MODEL.md`](docs/SECURITY_MODEL.md).

## Supported versions

Only the latest commit on `main` gets fixes until 1.0.
