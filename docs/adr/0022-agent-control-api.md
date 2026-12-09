# 0022. Agents start agents through a server control API, exposed over MCP

- Status: Proposed
- Date: 2026-12-08
- Deciders: owner, Claude session
- Number: provisional; the next free number is taken when the branch lands.

## Context
An agent in a Jetty terminal should start other agents in new tabs with a prompt, wait for them, read their results
and stop them, across vendors (#136). Design: `docs/superpowers/specs/2026-12-08-agent-control-design.md`. The server
already owns every terminal, launches profiles, reads agent status (OSC 7501 and adapters) and gives each terminal
`JETTY_TERMINAL_ID` (ADR-0019), so it is the natural owner of this.

## Decision
- **One control API on the server socket** (spawn, list, status, wait, result, stop). Every way in is a thin client
  of it.
- **MCP is the first way in.** `jetty-server mcp` is a stdio MCP server over the control API, given per process to
  agents Jetty launches and offered globally through the consent dialog. A `jetty agent …` CLI follows with v2 CLI
  control.
- **Jetty implements MCP itself,** on `serde_json` with threads and blocking I/O, and checks it against Claude Code
  and Codex each release.
- **The prompt goes through the adapter's launch plan,** placed on the command line in the agent's syntax, never read
  as a flag, and never typed into the terminal.
- **Only `spawnable` profiles can be spawned, and the child's permissions come from its profile.** The caller supplies
  the prompt and placement only. The tool shows each profile's permission mode so the caller's approval step sees it.
- **Caps on live children per terminal and on depth,** as settings.
- **Permission prompts belong to the user.** No operation answers a child's prompt.
- **The per-terminal token attributes a request to a terminal; it is not a security boundary** against processes of
  the same user.
- **Replies carry content, not server-side paths,** so a remote client (#137) can use the same API.

## Alternatives considered
- **A CLI first.** Lost: agents use typed MCP tools more reliably than help text, and both are thin clients of the
  same API, so the order only decides which ships first.
- **Typing the prompt into the new terminal.** Lost: it races the agent's start-up and depends on the agent's input
  handling.
- **Leaving it to each agent's own subagents and teams.** Lost: they are invisible to the user, single-vendor, and
  end with their parent.
- **The official Rust MCP SDK (`rmcp`).** Lost: it runs on tokio, which ADR-0011 keeps out of the server, so it would
  need its own binary and dependency tree for a surface of six tools over stdio. Revisit if Jetty's MCP surface grows
  well past that (resources, prompts, more servers).
- **Letting the caller pass flags or a permission mode.** Lost: a restricted parent could start an unrestricted
  child without any reviewer seeing it.
- **Letting a parent answer its children's permission prompts.** Lost: the same escalation.

## Consequences
- Easier: mixed-vendor sessions; the v2 CLI and the new-agent dialog reuse the API.
- Harder: the server tracks parent links and caps; adapters gain a prompt in `LaunchRequest` and a last-answer
  output.
- Must do: a Codex adapter for cross-vendor results; tracking MCP protocol revisions ourselves; a token per terminal.
