export const meta = {
  name: 'build-in-waves',
  description: 'A change over several crates: plan the shared parts first, build the rest in waves of crates that do not overlap, join the copies',
  whenToUse: 'A change that touches several crates and that the owner asked to give to several agents. args: {task, root}',
  phases: [
    { title: 'Plan', detail: 'what is shared, who writes which crate' },
    { title: 'Shared', detail: 'one agent writes the common part' },
    { title: 'Build', detail: 'one agent per crate set, then one build per wave' },
    { title: 'Join', detail: 'copies found by scripts/sym become one' },
  ],
}
if (!args || !args.task || !args.root) throw new Error('args: {task: "what to build", root: "/path/of/the/worktree"}')
const RULES = `Work only in ${args.root}; use absolute paths. CLAUDE.md there holds the rules.
Before you write a function or a type, look for it: cd ${args.root} && scripts/sym search <English words>. Found: call it. A new shared one: scripts/sym claim NAME "what it does" --as <your part> first.
Write files with Edit and Write only, never by a shell: the write gate stands there. If it refuses, do what it says; do not go round it.
Do not commit, do not switch branches.`
const str = { type: 'string' }, list = { type: 'array', items: str }
const PLAN = { type: 'object', required: ['contracts', 'shared', 'parts'], properties: {
  contracts: { type: 'array', items: str, description: 'changes crates/we-contracts would need; empty if none' },
  shared: { type: 'array', items: { type: 'object', required: ['name', 'crate', 'does', 'signature'], properties: { name: str, crate: str, does: str, signature: str } } },
  parts: { type: 'array', items: { type: 'object', required: ['name', 'crates', 'brief', 'needs'], properties: {
    name: str, crates: { ...list, description: 'directories under crates/ (or laws) this part alone writes' }, brief: str, needs: { ...list, description: 'names of the parts that must be done before' } } } },
} }
const DONE = { type: 'object', required: ['done', 'open'], properties: { done: str, open: { ...list, description: 'what is not done or not sure, and why' } } }

phase('Plan')
const plan = await agent(`${RULES}
You are the planner; write no code. Task: ${args.task}
Read what is there. Give: shared = every function, type or constant that two parts would otherwise both write (only what does not exist yet); parts = as few as the work allows, each with the crates it alone writes; contracts = what would have to change in crates/we-contracts.`, { schema: PLAN, label: 'planner' })
if (!plan) throw new Error('no plan')
if (plan.contracts.length) return { stopped: 'contracts first: a commit of their own (scripts/sym claim contracts), before this starts', plan }

// Waves by plain code: a part waits for what it needs, and no two of one wave write the same crate.
const waves = [], finished = new Set()
let left = plan.parts.slice()
while (left.length) {
  const wave = [], taken = new Set()
  for (const p of left) {
    if (p.needs.every(n => finished.has(n)) && !p.crates.some(c => taken.has(c))) { wave.push(p); p.crates.forEach(c => taken.add(c)) }
  }
  if (!wave.length) throw new Error('the parts wait for each other or for a part that is not in the plan: ' + left.map(p => p.name).join(', '))
  wave.forEach(p => finished.add(p.name))
  left = left.filter(p => !wave.includes(p))
  waves.push(wave)
}
log(waves.map((w, i) => `wave ${i + 1}: ${w.map(p => p.name).join(', ')}`).join('; '))

const open = []
const keep = r => { if (r) open.push(...r.open); else open.push('an agent gave no answer') }
if (plan.shared.length) {
  phase('Shared')
  keep(await agent(`${RULES}
Write only these shared items, each with a test, nothing else:\n${JSON.stringify(plan.shared, null, 1)}`, { schema: DONE, label: 'shared' }))
}
const shared = plan.shared.map(s => `${s.crate}: ${s.signature}`).join('\n') || 'none'
for (const [i, wave] of waves.entries()) {
  phase('Build')
  const got = await parallel(wave.map(p => () => agent(`${RULES}
Your part: ${p.name}. ${p.brief}
You alone write these, and you write nothing else: ${p.crates.join(', ')}. Need something elsewhere: say it in open.
The shared items exist already, call them:\n${shared}
Do not build; one agent builds after the wave.`, { schema: DONE, label: p.name, phase: 'Build' })))
  got.forEach(keep)
  keep(await agent(`${RULES}
Wave ${i + 1} is written. Compile the whole workspace with its tests (CARGO wrapper /mnt/D/we-wt/wecargo, test --workspace --no-run --keep-going), run the tests of ${[...new Set(wave.flatMap(p => p.crates))].join(', ')} and crates/we-invariants, and mend what this wave broke. Never widen a test to make it pass.`, { schema: DONE, label: `build ${i + 1}`, phase: 'Build' }))
}
phase('Join')
keep(await agent(`${RULES}
Run scripts/sym dupes --new. Make one of each pair: the lower crate keeps it, the others call it. Two that only look alike: scripts/sym allow A B "why". Then the whole workspace must compile with its tests.`, { schema: DONE, label: 'joiner' }))
return { waves: waves.map(w => w.map(p => p.name)), shared: plan.shared.map(s => s.name), open }
