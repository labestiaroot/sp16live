---
title: "sp16live Architecture Topology"
type: playbook
date: 2026-12-28
tags: [cartographer, topology, architecture]
aliases: ["Architecture Topology"]
---
# Architecture Topology

Back to [[_index]]. Related: [[01-playbooks/stack-fingerprint]] and [[04-agent-telemetry/testing-pyramid-baseline]].

- **Top-Level Modules:** 9
- **Circular Dependencies (Tarjan SCC):** 0

## Module Graph

```mermaid
flowchart LR
  ws["Workspace Root"]
  mod_crates["crates (173 files)"]
  ws --> mod_crates
  mod_docs["docs (251 files)"]
  ws --> mod_docs
  mod_native["native (8 files)"]
  ws --> mod_native
  mod_packaging["packaging (4 files)"]
  ws --> mod_packaging
  mod_scripts["scripts (10 files)"]
  ws --> mod_scripts
  mod_site["site (19 files)"]
  ws --> mod_site
  mod_vault["knowledge-vault (5 files)"]
  ws --> mod_vault
  mod_agents[".agents (8 files)"]
  ws --> mod_agents
  mod_ci[".github (5 files)"]
  ws --> mod_ci
```
