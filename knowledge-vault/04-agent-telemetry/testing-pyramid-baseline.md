---
title: "sp16live Testing Pyramid Baseline"
type: telemetry
date: 2026-12-28
tags: [telemetry, qa, pyramid]
aliases: ["Testing Pyramid Baseline"]
---
# Testing Pyramid Baseline

Back to [[_index]]. Related: [[01-playbooks/architecture-topology]].

- **Technical Debt Index (TDI):** 15 / 100 (lower is better)
- **L0 Static Score:** 100 / 100 (cycles=0, unusedExports=0, antiMockViolations=0)
- **L1 Unit Tests:** 413 (`#[test]` functions in `crates/*/src/**/*.rs`)
- **L2 Integration Tests:** 275 (`#[test]` functions in `crates/*/tests/**/*.rs`)
- **L3 E2E Tests:** 22 Wire-to-Glass workflows (`WF-01..WF-22` via `sp16-sim --headless-smoke`; `688` total `#[test]` functions across `crates/`)
- **L4 Resilience Tests:** 0 measured in-repo (Mutation Status: `SCHEDULED / PENDING` — isolated `cargo-mutants` sweep pending; not claimed as `100%`)
