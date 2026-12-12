# Boo — notes for Claude Code

[AGENTS.md](AGENTS.md) covers architecture, build commands, project structure
and conventions. Read it first. This file adds working rules.

## Working rules

- Ask about scope before implementing: a pointer, or the full change? Library
  author or consumer view? When the user only wants validation, give that.
- New state: ask whether it is global (`AppSettings`) or per tab before
  writing it.
- Bug fixes: check the surrounding behavior for regressions. After 3 failed
  attempts at one approach, stop and propose another.
- Use pnpm, never npm or npx.
- Shell scripts must run on bash 3.2: no associative arrays, no bash 4+ features.

## Running a dev build

`make run` starts `boo-gui` on `~/.boo/boo-dev.sock`. It shares the settings,
`~/.boo/session.json` and `~/.boo/run/` with an installed Boo; only the socket
differs.

- Never `pkill Boo`, `pkill boo-gui` or `killall`: it also kills the installed
  app. Stop the dev build by PID.
- The dev build saves the session only with `--save`. Back up
  `~/.boo/session.json` first when you pass it.

## Before commit and push (in this order)

1. Format: `make format`.
2. Lint: `make lint` must be clean (the CI `rust` job runs the same).
3. Test: `make test` must report 0 failures.
4. Commit in conventional style (`type(scope): subject`), with no attribution.
   Then `git push`.
5. Check CI with `gh run list --limit 3`. On failure, read
   `gh run view <id> --log-failed`, fix the cause, and repeat steps 1-4.

CI skips every job, release included, when the newest pushed commit starts
with `chore` or `docs`. Push a `feat`/`fix` commit last if it should release.

A local pass does not guarantee a CI pass. CI runs on Linux, macOS and Windows
with default settings, but local tests read your real settings. A test that
depends on a setting must pin it and restore it.
