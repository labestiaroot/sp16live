---
trigger: glob
globs: "mcp/**/ui/**/*.html, ui/**/*.{html,css,js,ts,tsx,jsx,vue,svelte}, frontend/**/*.{html,css,js,ts,tsx,jsx}"
description: "Wire-to-Glass UI security, strict CSP, accessibility, and responsive layout standards."
---

# UI Wire-to-Glass & MCP App Standards

1. **Strict CSP & Zero `innerHTML`:** Build DOM trees strictly with `document.createElement` and `textContent`. Never assign untrusted data to `innerHTML`, `outerHTML`, or `insertAdjacentHTML`, and never rely on external CDNs.
2. **Light/Dark Theme Tokens:** Honor Antigravity CSS host variables (`--color-bg`, `--color-fg`, `--color-surface`, `--color-border`, `--color-accent`) with clean fallbacks for both light and dark modes.
3. **Responsive & Accessible:** Support narrow panes down to `375px` width without horizontal overflow, maintain `>= 44px` interactive tap targets, full keyboard focus navigation, and ARIA roles/labels.
4. **Dual-Mode Fidelity:** Every MCP App view must remain functionally mirrored by plain-text/JSON tool output for CLI and headless IDE users.
