# Resume the integration
Current run (2026-12-21): workflow world-engine-integrate-v3, runId wf_5442ae97-c5c (launched from a root session in /root).
Script: /root/.claude/projects/-root/e3dab674-c3ac-4069-b600-e5780953ba0a/workflows/scripts/world-engine-integrate-v3-wf_5442ae97-c5c.js
Resume: Workflow({scriptPath, resumeFromRunId: 'wf_5442ae97-c5c', args: same chunk list (the plan of wf_f3f67763-98e + a "cli" chunk)})
History: wf_f3f67763-98e (integrate-v2-tail) died when the PC froze from parallel builds. Its 10 half-done fixer worktrees were saved as "WIP ... NOT verified" commits on their fix/we-world-* branches, and v3 continues from them.
Builds: agents must use /mnt/D/we-wt/wecargo (at most 3 builds at once, 7 GB RAM each, -j 4), never plain cargo.
