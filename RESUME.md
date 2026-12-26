# Resume the integration
State on 2026-12-26 11:30 EET: all fix/r1-* branches are merged into main (last merge 0b40d43, notes 88b637f). Full suite on the merged tree: 4020 passed, 0 failed, 3 ignored. Snapshot format 16. Nothing is half-merged.
Next, in this order:
1. The 6 problems found by verify:merged-by-hand (journal of wf_4d0cc7e4-660): DECISIONS 21 names a wrong cause; spec s01 line 1391 contradicts DECISIONS 22; silent fallbacks in we-space (flats_in, people_in_flat, hours_of); no test for the space.transport defaults; WorldActionContext does not get the world's space config; stale status notes. Some may already be fixed by r1-space-place-graph: check first.
2. The smaller findings of the read passes (field `minor` in /mnt/D/we-wt/.locks/read-*.json, 548 of them): keep only the ones that make the running world wrong.
3. Open requests: OPEN and PARTLY entries in requests/.
4. Speed plan (agreed with the owner 2026-12-25): widen the fingerprint reference (more seeds, a larger world); profile a release build of `we run --live`; exact speedups one at a time, each kept only if every fingerprint stays bit-identical (a golden is never re-blessed for a speedup): spatial index for neighbours, skip a person whose inputs did not change, no rebuilding of the same tables, independent parts on several cores; measure again; an approximate scheme only after asking the owner.
How work goes (owner): read with many agents at once, build, test and merge one branch at a time; affected crates first, the full suite once right before the merge.
Builds: use /mnt/D/we-wt/wecargo, never plain cargo (parallel plain cargo froze the PC on 2026-12-21).
Tokens: /mnt/D/we-wt/gate.py.
Scripts of the runs: /root/.claude/projects/-root/f79e0268-5c56-49e9-9b0c-13ccbfa5c113/workflows/scripts/ (newest: world-engine-build-v10-wf_532bca42-a9d.js); journals: subagents/workflows/<runId>/journal.jsonl next to them. A run can be resumed only from its own session.
