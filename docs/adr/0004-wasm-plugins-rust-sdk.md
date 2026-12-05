# 0004. Plugins are sandboxed WASM, with Rust as the only supported SDK

- Status: Accepted (implementation in v3)
- Date: 2026-12-05
- Deciders: owner, Claude session

## Context
The app must be pluggable (agent adapters, context providers), but plugins must never slow down typing or drawing, and the owner doesn't want Python or Java plugins.

## Decision
Plugins compile to WASM and run in `wasmtime`, with a WIT/component-model interface, capability permissions and per-call time limits. They're event-driven only and never on the hot path. Rust is the only documented SDK. Simple cases (e.g. "process `psql` → label from `-d`") are declarative rules in the settings file. Until v3, the same extension points exist as in-tree trait impls (`AgentAdapter`, `ContextProvider`).

## Alternatives considered
- Native dylibs: no sandbox, unstable ABI.
- Out-of-process plugins in any language: no cross-platform sandbox, and unwanted languages.

## Consequences
The core's port traits must be designed so a WASM shim can implement them later. Keep them message-shaped (owned data in, owned data out), with no borrowed callbacks.
