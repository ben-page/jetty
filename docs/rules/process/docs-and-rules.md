# Docs and rules

Read when: changing a rule file, `CLAUDE.md`, the standards, an ADR, a user guide, or a code comment.

## Where a rule goes

- **Put each text in its one home:** how we work in `docs/rules/process/`; how code is built in
  `docs/engineering/standards.md`; why an expensive decision was made in a new ADR; work for later in an issue.
- **Keep `CLAUDE.md` a short router: what the repo is, where to look, and `core.md`.** Why: it's loaded into every
  session.
- **Never edit an accepted ADR except its status line; supersede it with a new one.**

## The write rule

- **State the rule, not its story; the story goes in the commit message.**
- **Replace or tighten existing text before adding.** A new rule that overlaps an old one rewrites it.
- **Write a doc as its current state, never a timeline: no "revised on" blocks or "used to" notes.** Git is the
  timeline. A spec or results doc may carry one "as of <date>" line.
- **Write each rule as: the rule, one imperative sentence; Why, when it isn't obvious; Bound, a known gap or limit;
  Deliberate, when the design looks wrong and isn't; Rejected, an alternative that must not come back; Enforced by, the
  test, hook or check that holds it.**
- **Never write in a rule file: dates, counts, commit hashes, measurements, or line numbers.** Why: they go stale.
  Measurements belong in results docs.

## User guides

- **Keep `docs/user/README.md` at that path, and list every guide in it.** Why: Help › User Guides opens it on
  GitHub's `main` (`USER_GUIDES_URL` in `crates/jetty-ui/src/help.rs`), and installed clients keep that address. A
  guide missing from it is unreachable from the app.

## Size limits

- **`CLAUDE.md` + `docs/rules/core.md` at most 10 KB together; every other file under `docs/rules/` at most 25 KB**
  (`wc -c`). A file at its limit splits by task; never trim a live rule to fit.

## Code comments

- **Write a comment only for what no other file says:** a contract the signature can't show, a trap for the next
  editor, a justified exception pointing at its rule.
- **Never restate a rule, narrate history, or cite task numbers, dates or measurements in a comment.**
- **Fix every comment your change made false, in the same change.**
