# ADR-0004: One cross-platform agent; UI out of process

Status: accepted

## Context
The directive suggests separate `windows-agent` and `linux-agent` services,
and requires that the UI never sits on the input path.

## Decision
* A single `mukiraflow-agent` binary. Platform specifics live in
  `mf-platform` behind `cfg(target_os)`.
* The desktop UI is a separate Tauri process. It talks to the agent over
  local IPC from M2 onward.

## Rationale
The orchestration (ownership, sessions, recovery) must behave the same on
every OS, and duplicating it per platform invites divergence. Keeping the UI
out of process means a WebView crash, freeze or update cannot affect input
routing.

## Consequences
The platform crate needs a backend trait per subsystem (input capture,
injection, display topology, clipboard). M3 defines it from the two real
implementations rather than speculating in advance.
