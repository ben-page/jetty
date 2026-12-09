# 0006. Domain vocabulary: window, workspace, tab, terminal, session, context

- Status: Accepted
- Date: 2026-12-05
- Deciders: owner, Claude session

## Context
"Session" was ambiguous (Zellij session vs. agent session). See spec §5.1.

## Decision
- Window: an OS window that shows one workspace.
- Workspace: a free-form named set of tabs; the Zellij-session equivalent, and the **only** grouping concept.
- Tab: holds terminals.
- Terminal: one pane, one PTY.
- Session: what a terminal runs, recorded for restore. Either an agent session (agent plus resume ID) or a command session (folder plus last command).
- Context: facts about where a terminal is (git repo/worktree/branch; plugins later). It drives labels and the Overview's sub-groups and never moves terminals.

These words are used identically in code (type names), UI copy and docs.

## Alternatives considered
A separate rule-based "group" concept beside workspaces: rejected by the owner as redundant.

## Consequences
Type names in `core` mirror this table exactly. UI strings use these words.
- In the UI, **pane** names one region of a tab's split (the Pane menu, Promote Pane to Tab); **panel** names only the activity panel (menus and dialogs design, 2026-12-08).
