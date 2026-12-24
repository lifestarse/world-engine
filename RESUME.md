# Resume the integration
Current run (started 2026-12-24): workflow world-engine-integrate-v6, runId wf_fe601865-ac9, same session.
Script: /root/.claude/projects/-root/f79e0268-5c56-49e9-9b0c-13ccbfa5c113/workflows/scripts/world-engine-integrate-v6-wf_fe601865-ac9.js
Journal: /root/.claude/projects/-root/f79e0268-5c56-49e9-9b0c-13ccbfa5c113/subagents/workflows/wf_fe601865-ac9/journal.jsonl
v6 (owner agreed): agents read and fix the next branch while the current one builds; before the merge only affected crates are tested, the full suite runs once right before the merge on the exact tree that becomes main. Order: r1-hazards-places, r1-effects-contract, r1-fight-ports, r1-act-facts-fields, r1-species-profile, r1-fight-records, r1-family-state-world, r1-society-port-planet, r1-dead-won, r1-check-script, r1-body-wiring, r1-far-skip-rollup, r1-space-place-graph. v6 builds nothing until /mnt/D/we-wt/.locks/v5-names-done exists (gate.py writes it when r1-names is finished).
Finishing r1-names only: workflow world-engine-integrate-v5-wide, runId wf_4d0cc7e4-660 (session f79e0268-5c56-49e9-9b0c-13ccbfa5c113, launched from /root).
Script: /root/.claude/projects/-root/f79e0268-5c56-49e9-9b0c-13ccbfa5c113/workflows/scripts/world-engine-integrate-v5-wide-wf_4d0cc7e4-660.js
Journal: /root/.claude/projects/-root/f79e0268-5c56-49e9-9b0c-13ccbfa5c113/subagents/workflows/wf_4d0cc7e4-660/journal.jsonl
How it works (owner's order, 2026-12-24): one branch at a time, many agents on it. Lead, implementers on separate files, review by reading from 8 angles until two clean passes, only then build and test, then goldens, verifiers with revert proofs, merge into main. Rounds repeat until nothing actionable is left.
Branch order: r1-names, r1-hazards-places, r1-effects-contract, r1-act-facts-fields, r1-family-state-world, r1-fight-ports, r1-fight-records, r1-species-profile, r1-society-port-planet, r1-dead-won, r1-check-script, r1-body-wiring, r1-far-skip-rollup, r1-space-place-graph.
Token limit (owner): 5 billion until 2026-12-25 09:00 local (07:00 UTC), counted by /mnt/D/we-wt/gate.py over the session's transcripts; after that a new window with the same limit.
Resume: Workflow({scriptPath, resumeFromRunId, args}) works only inside that same session. From another session: save uncommitted worktree edits as "WIP: ... (NOT verified)" commits, see in git log main which fix/r* branches are merged, and start a new run with the rest.
Width (owner, 2026-12-24): up to 100 agents at once while nothing builds (CLAUDE_CODE_WORKFLOW_MAX_CONCURRENT_AGENTS=100 in /root/.claude/settings.json); one builder only. A run holds at most 1000 agents, so it stops before a branch it may not finish; start the next run with the branches in its result's `left`.
History:
- wf_f1fae21f-ebf (v5, up to 8 agents at once) was replaced after 5 minutes; nothing changed.
- wf_f3f67763-98e (v2 tail) died when the PC froze from parallel builds.
- wf_5442ae97-c5c (v3) merged all 19 we-world chunks and goldens-v3, then stopped on 2026-12-21 in coordinator round 1. r1-sheltered-day-decision and r1-docs-decisions were merged by hand on 2026-12-24 (65c5acb, bade81c).
- wf_90bb7ace-4b1 (v4, branches in parallel) was stopped on the owner's order after 16 minutes; nothing merged, its edits are WIP commits.
Builds: use /mnt/D/we-wt/wecargo, never plain cargo.
