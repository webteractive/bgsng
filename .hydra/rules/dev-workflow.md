---
always: true
commands:
    - git switch -c
    - git checkout -b
    - git worktree add
    - git branch
triggers:
    - starting development work
    - a skill or workflow wants a feature branch or worktree
---

# Dev Workflow

## Dev work stays on main
Commit development work straight to main. Never create a feature branch or a git worktree unless the maintainer explicitly asks for one, even when a skill (superpowers worktrees, executing-plans, finishing-a-development-branch) says to. This changes where commits land, not whether to ask: committing and pushing still need his OK (the maintainer, 2026-12-14).
