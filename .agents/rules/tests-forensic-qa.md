---
trigger: glob
globs: "tests/**/*, **/*.test.{js,ts,tsx}, **/*.spec.{js,ts,tsx}, **/test_*.py, **/*_test.{go,rs}"
description: "Forensic QA, executable assertions, and Separation of Duties rules for test suites."
---

# Forensic QA & Testing Rules

1. **Strict QA SoD:** Test engineers (`qa-test-engineer`, `opencode-qa-runner`) may write only inside `testDirs`. Never modify production source files from a QA session.
2. **Executable Assertions Required:** Every test file must assert real runtime behavior across nominal and adversarial/bad-path inputs. Static `.includes()` checks on raw UI files without runtime/DOM execution are forbidden.
3. **Temp Isolation:** Subprocess, hook, MCP, and mutation tests must execute inside isolated `os.tmpdir()` directories and clean up all temporary artifacts in `finally` blocks.
4. **Honest Telemetry:** Never assert fake coverage percentages or fabricated fuzzing counts; test real failure modes, boundary values, and rollback guarantees.
