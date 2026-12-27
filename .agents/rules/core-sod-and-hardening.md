---
trigger: glob
globs: "lib/**/*.js, scripts/**/*.js, mcp/**/*.js, src/**/*.{js,ts,py,go,rs}"
description: "Core production code Separation of Duties, security hardening, and zero-mock standards."
---

# Core Production Hardening Rules

1. **Zero-Touch & SoD:** Only authorized L2 backend/core specialists (or audited OpenCode `build` runs with matching `--role`) may modify production modules. Never edit `tests/` from the same session.
2. **Zero External Shell Spawns:** Use `spawnSync`/`spawn` with explicit argv arrays and `shell: false`. Never concatenate user or workspace strings into `exec` / `sh -c` / `cmd /c`.
3. **Atomic Persistence:** Write all state, checkpoint, ledger, and vault files atomically (`.tmp` + `fsync` + `rename`) and enforce `realpathSync` workspace/vault jailing on every path argument.
4. **Zero Production Mocks:** Never ship `TODO`, `FIXME`, `not implemented`, or mock/stub returns in production paths.
5. **Acyclic Architecture:** Maintain zero circular dependencies (`suiteorch audit` verifies via Tarjan SCC).
