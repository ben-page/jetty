# Tracking work

Read when: you find a bug, defer something, finish a plan, or need to know what's open.

- **Track work as GitHub issues on `ben-page/jetty`, with the `gh` CLI; never as a TODO in markdown or code.** Why: a
  note in a file is invisible to the next session and never closes. `gh issue create --title … --body … --label …`;
  list with `gh issue list`.
- **Issues are public: write them for strangers.** No private paths beyond the repo, no employer content, no secrets
  ([public repo](public-repo.md)).
- **Label every issue with one kind: `bug`, `perf`, `feature`, `chore`, `docs`; add `blocked` when it waits on
  something, and say what in the body.**
- **File a bug before fixing it, however small, and close it from the fixing commit (`Fixes #<n>` in the message, which
  closes it when `main` reaches GitHub).**
- **When a plan defers something (a review's minor finding, a follow-up check), file it as an issue that stands on its
  own and names the plan's filename, without a link.** Why: the plan is deleted when it retires, and a link to it dies.
  Bound: a plan's checkboxes track the plan itself, not deferred work.
- **Before `main` has been pushed, `Fixes #<n>` closes nothing: close the issue by hand with `gh issue close <n>
  --comment "landed in <sha>"` after `scripts/land.sh` prints the sha.**
