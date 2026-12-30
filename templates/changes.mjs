#!/usr/bin/env node
// Says to Pile which Scenarios and Screens there are, for "What changed" of a
// Thread: `changes` in .pile/shared/hunt.toml. Pile runs it every few seconds
// while the suite runs and once at the end, and compares with the default
// branch itself. The words are those of docs/checks.md in Pile.
//
// It reads what templates/pile.sh and Hunt leave in the folder of the Check:
// .hunt/ci/list.json, selection.txt, messages.ndjson, `ended`, and the
// screens.json of the run. Usage: node changes.mjs, in that folder.
import { existsSync, readFileSync, readdirSync, statSync } from 'node:fs';
import { join } from 'node:path';

const root = process.env.HUNT_CI_PROJECT_DIR || '.', ci = join(root, '.hunt/ci');
// Pile takes 200 parts and files of 10 MB.
const SCREENS = 190, BYTES = 10_000_000;
const read = (file) => { try { return readFileSync(join(ci, file), 'utf8'); } catch { return ''; } };
// OpenUI Lang writes texts as JSON does.
const s = (text) => JSON.stringify(text);

if (!read('list.json')) { console.error('Hunt did not get as far as listing its Scenarios. The output of the Check says why.'); process.exit(1); }
const list = JSON.parse(read('list.json'));
/** `/any/where/features/a.feature:12` and `features/a.feature:12` are the same Scenario. */
const same = (long, short) => long === short || long.endsWith(`/${short.replace(/^\.?\//, '')}`);

// A name has to be the same on the default branch, so it has no line in it.
// The Feature stands before it only where two Features use the same name.
const features = new Map();
for (const x of list) features.set(x.name, (features.get(x.name) ?? new Set()).add(x.feature));
const seen = new Map(), names = new Map();
for (const x of list) {
  const name = features.get(x.name).size > 1 ? `${x.feature}: ${x.name}` : x.name, n = (seen.get(name) ?? 0) + 1;
  seen.set(name, n);
  names.set(x.id, n > 1 ? `${name} (${n})` : name);
}
const nameOf = (id) => { for (const [long, name] of names) if (same(long, id)) return name; return undefined; };

const tests = new Map(), lines = new Map(), pickles = new Map(), cases = new Map(), runs = new Map();
let over = existsSync(join(ci, 'ended'));
const at = (t) => t.seconds + t.nanos / 1e9;
const nodes = (x) => {
  if (Array.isArray(x)) { for (const y of x) nodes(y); return; }
  if (!x || typeof x !== 'object') return;
  if (typeof x.id === 'string' && x.location) lines.set(x.id, x.location.line);
  for (const y of Object.values(x)) nodes(y);
};
for (const line of read('messages.ndjson').split('\n')) {
  let m;
  // The last line can be half written.
  try { m = JSON.parse(line); } catch { continue; }
  if (m.gherkinDocument) { lines.clear(); nodes(m.gherkinDocument); }
  else if (m.pickle) pickles.set(m.pickle.id, `${m.pickle.uri}:${lines.get(m.pickle.astNodeIds.at(-1))}`);
  else if (m.testCase) cases.set(m.testCase.id, pickles.get(m.testCase.pickleId));
  else if (m.testCaseStarted) runs.set(m.testCaseStarted.id, { id: cases.get(m.testCaseStarted.testCaseId), from: at(m.testCaseStarted.timestamp), status: 'pass', why: null });
  else if (m.testStepFinished) {
    const run = runs.get(m.testStepFinished.testCaseStartedId), { status, message } = m.testStepFinished.testStepResult;
    // Steps after one that failed are skipped, and say nothing new.
    if (!run || run.status === 'fail' || status === 'PASSED') continue;
    run.status = status === 'SKIPPED' || status === 'PENDING' ? 'skip' : 'fail';
    if (run.status === 'fail') run.why = message ? message.split('\n')[0].replace(/^Error: /, '') : status === 'UNDEFINED' ? 'A Step has no definition' : status === 'AMBIGUOUS' ? 'A Step has several definitions' : null;
  } else if (m.testCaseFinished && !m.testCaseFinished.willBeRetried) {
    const run = runs.get(m.testCaseFinished.testCaseStartedId), name = run?.id && nameOf(run.id);
    if (name) tests.set(name, { status: run.status, seconds: Math.round((at(m.testCaseFinished.timestamp) - run.from) * 10) / 10, why: run.why });
  } else if (m.testRunFinished) over = true;
}
// On the default branch there is no selection: everything runs.
const chosen = existsSync(join(ci, 'selection.txt')) ? read('selection.txt').split('\n').map((x) => x.trim()).filter(Boolean).map(nameOf) : [...names.values()];
if (!over) for (const name of chosen) if (name && !tests.has(name)) tests.set(name, { status: 'wait', seconds: null, why: null });

// Screens stand in the run's folder once it is over. Without messages nothing ran, and a folder is from another time.
const screens = new Map();
if (over && tests.size) {
  const dir = join(root, '.hunt/runs'), files = existsSync(dir) ? readdirSync(dir).map((x) => join(dir, x, 'screens.json')).filter((x) => existsSync(x)) : [];
  const newest = files.toSorted((a, b) => statSync(b).mtimeMs - statSync(a).mtimeMs)[0];
  for (const x of newest ? JSON.parse(readFileSync(newest, 'utf8')) : []) {
    // The path is absolute, and this may run where the folder has another one.
    const [, rest] = /\/\.hunt\/runs\/(.+)$/.exec(x.screenshot ?? '') ?? [], file = rest && join(dir, rest);
    if (!file || !existsSync(file) || statSync(file).size > BYTES) continue;
    const name = x.state ? `${x.screen}, ${x.state}` : x.screen, by = names.get(x.scenario_id) ?? nameOf(x.scenario_id), had = screens.get(name) ?? { file, by: new Set() };
    if (by) had.by.add(by);
    screens.set(name, had);
  }
}
if (screens.size > SCREENS) console.error(`Only the first ${SCREENS} of ${screens.size} Screens are shown.`);

const parts = [`Tests("Scenarios", ${names.size}, [${[...tests].map(([name, t]) => `Test(${s(name)}, "${t.status}", ${t.seconds ?? null}, ${s(t.why ?? null)})`).join(', ')}])`,
  ...[...screens].slice(0, SCREENS).map(([name, x]) => `Screen(${s(name)}, ${s(x.file)}, ${s([...x.by])})`)];
console.log(`root = Changes([p${parts.map((_, i) => i).join(', p')}])`);
parts.forEach((p, i) => console.log(`p${i} = ${p}`));
