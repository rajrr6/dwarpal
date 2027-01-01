---
name: maker-checker
description: Build a dwarpal change with two separate agents, a maker that writes it and a checker that reviews and tests it, looping until the checker approves. Use for "/maker-checker <task>" or when asked to build something with maker-checker.
---

# Maker-checker

Run the task in `$ARGUMENTS` through two agents that never share context:
the `maker` writes, the `checker` verifies. The four-eyes split is the
point, so do not do either agent's job yourself. The goal is that the user
only has to say what they want and, unless auto-merge is on, approve the
merge.

Settings are in `.claude/maker-checker.json`:

- `auto_merge`: when `true`, an approved change whose CI is green is merged
  to `main` without asking the user. The user turned it on on 2027-01-01.
  When `false`, the user approves each merge.
- `max_rounds` (default `3`): maker/checker rounds before giving up.
- `merge_method` (default `squash`).

## Steps

1. **Set up.** Make sure the work is on a feature branch, never `main`.
   Record the base: `BASE=$(git rev-parse HEAD)`.
2. **Round 1, make.** Start the `maker` agent with the task, word for word,
   and the base commit. Wait for its `MAKER REPORT`.
3. **Check.** Start a **new** `checker` agent each round (fresh context, so
   it does not inherit the maker's view). Give it: the task word for word,
   the base commit, and the maker's report. Do not add your own opinion of
   the change. Wait for its `CHECKER VERDICT`.
4. **Loop.** If the verdict is `CHANGES REQUESTED`, start the `maker` again
   with the task and the checker's findings, then run a fresh `checker`
   on `BASE..HEAD`. Stop after `max_rounds` rounds.
5. **Ship.** On `APPROVE`: push the branch, open a pull request to `main`
   with the last maker report and checker verdict in its body, and wait for
   CI. If CI fails, that is a new round: give the maker the failing job's
   output, then check again.
   - `auto_merge: false`: mark the PR ready for review and ask the user to
     approve the merge. That is their only step.
   - `auto_merge: true`: once every CI check is green, merge it with
     `merge_method`
     (`gh api -X PUT repos/rajrr6/dwarpal/pulls/<n>/merge -f merge_method=squash`).
     Never merge with a failing or pending check, and never
     merge a PR the checker did not approve at its current head commit.
6. **Report.** Tell the user, briefly:
   - the verdict and how many rounds it took,
   - what was built (from the last maker report),
   - every finding still open, with its severity,
   - what was not checked (for example benchmarks).
   If `max_rounds` rounds end without approval, say so plainly and list what the two
   agents disagree on; the user decides.

## Rules

- The checker's `APPROVE` alone is never permission to merge: merging also
  needs green CI, and either `auto_merge: true` or the user's yes.
- Never tag or publish a release, and never bump the version for one: the
  user publishes each release.
- Only the user changes `auto_merge`. Neither agent edits
  `.claude/maker-checker.json`; the checker flags any diff that does.
- Never edit the maker's code between rounds to help it pass, and never
  edit the checker's findings.
- If the maker changes or deletes a test the checker relied on, the next
  checker must be told which test, so it can judge whether that was fair.
