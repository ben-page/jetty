# Agent control: agents that start agents — design

Status: draft, awaiting the owner's approval.

Tracking: #136. Decision: [the agent control ADR](../../adr/0022-agent-control-api.md) (proposed). Parent spec:
[§8](2026-12-04-agent-terminal-design.md#8-version-2--worktree-and-agent-conveniences). Remote clients, kept in mind
but not built: #137.

## 1. Intent

An agent running in a Jetty terminal starts other agents in new tabs with a prompt, waits for them, reads their
results and stops them. Children can be any vendor's agent: Claude Code starts Codex, and Codex starts Claude Code.

What Jetty adds that an agent's own subagents don't:
- **Visible and interactive.** A child is a full terminal. The user can watch it, answer it or take it over; a
  subagent shows only a summary to its parent.
- **Any vendor.** Spawn, wait, result and stop behave the same for every agent with an adapter, so one session can
  mix vendors (one implements, another reviews).
- **Lasting.** The server owns the child's terminal, so it outlives the parent's session.
- **One place to supervise.** Every child appears in the Overview, the inbox and the tray.

Not in scope, because agents already have them: roles (a profile with a prompt already is one) and messaging between
two Claude sessions (Claude Code has its own).

## 2. The first plan

1. A control API on the server socket.
2. `jetty-server mcp`: a stdio MCP server over that API.
3. Spawn, list, status, wait, result and stop.
4. Spawnable profiles, caps, and an option to confirm every spawn.
5. The Overview tree; a child's permission prompts go only to the user.
6. A Codex adapter.

Version: v2, beside CLI control (owner's decision, 2026-12-08).

## 3. Design

### 3.1 The control API
- New request and reply messages in `jetty-protocol`, served by the server on its existing socket to a control
  client (the same kind of client the v2 CLI will be, §5.4 of the parent spec). Whether control clients get their own
  hello or socket is the plan's call.
- Operations:
  - `spawn { profile, prompt, placement, title? } → child id`. Placement: a new tab next to the caller (default) or a
    split of the caller's tab.
  - `list → children of the caller, with status`.
  - `status { id } → status` (working, needs you, done, error, exited, from the status engine).
  - `wait { ids, until: any | all, timeout } → statuses`. It returns at the timeout with the current statuses; the
    caller calls again. MCP clients time out long calls, so the timeout is capped (the plan finds the value).
  - `result { id } → text`: the child's last answer, from its adapter. A child whose adapter can't read results
    returns its status only.
  - `stop { id, descendants }`: ends the child as closing its terminal would (its session goes to Recently closed).
- **Caller identity.** Every terminal gets a new environment variable, `JETTY_CONTROL_TOKEN`, an unguessable value
  the server maps to that terminal, set beside `JETTY_TERMINAL_ID` so a profile can't override it. Requests without a
  valid token are refused. The token attributes a request to a terminal (a child lands in its caller's workspace and
  under its caller in the tree); it is not a security boundary against processes of the same user (§4).
- **Content, not paths.** Replies carry text (a result, a title), never a path to a file on the server's machine, so
  a remote client (#137) can use the same API.

### 3.2 `jetty-server mcp`
- A subcommand of the server binary, like `jetty-server hook`: it speaks MCP on stdin/stdout and the control API on
  the socket. Tools: `spawn_agent`, `list_agents`, `agent_status`, `wait_for_agents`, `agent_result`, `stop_agent`.
  `spawn_agent` describes the spawnable profiles in its schema, with each one's permission mode, so the caller's own
  approval step shows what it is starting.
- **Given per process.** An agent Jetty launches from a profile gets the MCP server through its adapter's launch
  plan, as hooks are given today (ADR-0019). The plan finds how each agent takes per-process MCP config.
- **Offered globally through consent.** A hand-typed agent sees the server only if it is in the user's global
  config. The adapter's global integration offers it through the existing consent dialog. Outside Jetty (no token)
  the server lists no tools.
- **Written in Jetty, no MCP SDK** (owner's decision, 2026-12-08). Newline-delimited JSON-RPC over stdio on
  `serde_json`, with threads and blocking I/O (ADR-0011): the start-up handshake and protocol version negotiation,
  `tools/list`, `tools/call`, `ping` and cancellation. The plan finds the current MCP protocol version and which
  revisions Claude Code and Codex accept.
- **Kept in step with MCP by tests against real clients:** each release checks `jetty-server mcp` with Claude Code
  and Codex.

### 3.3 Spawning
- Only profiles with `spawnable = true` can be spawned. Default: false.
- The child's command, arguments and permission mode come from its profile. The caller supplies the prompt and the
  placement, nothing that reaches the command line except the prompt through the adapter (§3.4).
- The client resolves profiles (ADR-0016), but a spawn comes from the server's side. The plan picks how the server
  gets a spawnable profile's launch: the client sends the spawnable set to the server, or asks a client to resolve
  each spawn. With no client attached, a spawn either waits or is refused; the plan decides.
- The server records the parent of every child, for the tree, `list`, `stop { descendants }` and the caps.

### 3.4 Passing the prompt
- `LaunchRequest` gains an optional prompt; the adapter's `launch_plan` places it on the command line in the agent's
  own syntax. The prompt is never typed into the terminal: typing races the agent's start-up.
- The prompt can never be read as a flag (the rule behind `--resume=<id>`, ADR-0019 R12). An over-long prompt is
  refused or passed through a file, by the adapter's rules; the plan sets the limit.
- A profile whose adapter can't take a prompt can't be spawned with one; the call fails with that reason.

### 3.5 Results
- The adapter's monitor already reads the agent's transcript. It reports the last answer as a new agent output; the
  host keeps the newest one per terminal, and `result` returns it. Adapters stay free of I/O (standards §1.3).

### 3.6 Caps and confirmation
- Settings: live children per terminal (default 12) and depth (default 12: the longest chain of parents above a
  child). A spawn past a cap is refused with the cap's name. Defaults are the owner's decision (2026-12-08).
- A setting, off by default, asks the user to confirm every spawn, showing the caller, the profile and the prompt.
  A refused spawn fails with that reason. In the first plan by the owner's decision (2026-12-08).

### 3.7 Oversight
- The Overview shows each child under its parent; a child's tab shows who started it. Closing a parent offers to
  close its children.
- A child's "needs you" and permission prompts go to the user only, through the inbox and the tray. The API has no
  operation that answers them: a parent able to approve its children's prompts could escalate.

### 3.8 The Codex adapter
- Status already works: Codex emits OSC 7501 (parent spec §7.2).
- The adapter adds the prompt at launch and the last answer from Codex's own session files. The plan finds Codex's
  current flags and file format before Task 1.

## 4. Security

- Any process of the user can already start agents (`claude -p … &`). Spawning adds no new power; it adds three risks,
  each with its control:
  - **Laundering permissions through a profile.** A child's permissions come from its profile, which no reviewer in
    the parent checks. Control: profiles opt in to `spawnable`, and `spawn_agent` shows the child's permission mode in
    its arguments so the parent's approval step sees it.
  - **Fan-out.** An injected prompt could start many agents. Control: the caps (§3.6).
  - **Children outlive their parent.** Control: every child is a visible tab in the tree, closable with its parent.
- The token (§3.1) is attribution, not a boundary: a process of the same user can read any terminal's environment.
- No API answers a child's permission prompt (§3.7).

## 5. Later

- `send_to_agent`: a follow-up message, typed at the child's prompt once it is idle. It works for any agent, because
  Jetty owns the terminal.
- Cost per agent and per tree from transcript usage; an optional budget that refuses new spawns.
- An audit log: who spawned what, when, with which prompt and profile.
- `spawn { worktree }` and `agent_diff { id }`, once v2's new agent in a new worktree and changed-files view exist.
- Restoring agent trees after a reboot (v2 restore records gain the parent link).
- The user's side of the same API: "new agent with this as its prompt" from selected output; the v2 new-agent dialog
  becomes a caller of the control API.
- A `jetty agent …` CLI, as part of v2 CLI control.
- Adapters for agents without OSC 7501 (v3, #20).
