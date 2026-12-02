// Checks a Cucumber Messages NDJSON file from `hunt run`:
//  1. every envelope validates against the official JSON schema,
//  2. @cucumber/query can read it (references resolve, statuses add up),
//  3. the gherkinDocuments and pickles agree with what the reference
//     implementation, @cucumber/gherkin, makes of the same sources,
//  4. @cucumber/html-formatter can render it.
// Usage: node validate-messages.mjs <messages.ndjson>
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import Ajv2020 from "ajv/dist/2020.js";
import { GherkinClassicTokenMatcher, Parser, AstBuilder, compile } from "@cucumber/gherkin";
import { IdGenerator, TestStepResultStatus } from "@cucumber/messages";
import { Query } from "@cucumber/query";

const file = process.argv[2];
const lines = readFileSync(file, "utf8").split("\n").filter(Boolean);
const envelopes = lines.map((l) => JSON.parse(l));

// 1. Schema.
const schema = JSON.parse(
  readFileSync(new URL("node_modules/@cucumber/messages/messages.schema.json", import.meta.url), "utf8"),
);
const ajv = new Ajv2020({ strict: false, allErrors: true });
const validate = ajv.compile(schema);
envelopes.forEach((e, i) => {
  assert.ok(validate(e), `envelope ${i + 1} (${Object.keys(e)[0]}) is invalid: ${ajv.errorsText(validate.errors)}`);
});
console.log(`schema: ${envelopes.length} envelopes valid`);

// Shape of the stream.
const kinds = envelopes.map((e) => Object.keys(e)[0]);
assert.equal(kinds[0], "meta");
assert.equal(kinds.at(-1), "testRunFinished");
assert.ok(kinds.indexOf("testRunStarted") > kinds.lastIndexOf("stepDefinition"));
assert.ok(kinds.lastIndexOf("pickle") < kinds.indexOf("testRunStarted"));

// 2. Query: everything resolves.
const query = new Query();
for (const e of envelopes) query.update(e);
const pickles = envelopes.filter((e) => e.pickle).map((e) => e.pickle);
const cases = envelopes.filter((e) => e.testCase).map((e) => e.testCase);
assert.equal(cases.length, pickles.length, "one testCase per pickle");
const caseIds = new Set(cases.map((c) => c.id));
const started = envelopes.filter((e) => e.testCaseStarted).map((e) => e.testCaseStarted);
assert.equal(started.length, cases.length);
for (const s of started) assert.ok(caseIds.has(s.testCaseId));
const stepIds = new Set(cases.flatMap((c) => c.testSteps.map((s) => s.id)));
const finishedSteps = envelopes.filter((e) => e.testStepFinished).map((e) => e.testStepFinished);
assert.equal(finishedSteps.length, stepIds.size);
for (const f of finishedSteps) assert.ok(stepIds.has(f.testStepId));
const definitionIds = new Set(envelopes.filter((e) => e.stepDefinition).map((e) => e.stepDefinition.id));
for (const c of cases) {
  const pickle = pickles.find((p) => p.id === c.pickleId);
  assert.ok(pickle, `testCase ${c.id} has a pickle`);
  assert.equal(c.testSteps.length, pickle.steps.length);
  c.testSteps.forEach((ts, i) => {
    assert.equal(ts.pickleStepId, pickle.steps[i].id);
    for (const d of ts.stepDefinitionIds ?? []) assert.ok(definitionIds.has(d));
  });
}
const statuses = {};
for (const f of finishedSteps) {
  statuses[f.testStepResult.status] = (statuses[f.testStepResult.status] ?? 0) + 1;
}
console.log("steps:", JSON.stringify(statuses));
const finished = envelopes.at(-1).testRunFinished;
const worst = finishedSteps.some((f) =>
  [TestStepResultStatus.FAILED, TestStepResultStatus.UNDEFINED, TestStepResultStatus.AMBIGUOUS].includes(
    f.testStepResult.status,
  ),
);
assert.equal(finished.success, !worst, "testRunFinished.success matches the step statuses");
assert.ok(query.findAllPickles().length === pickles.length);

// 3. Same sources through the reference parser.
const docs = envelopes.filter((e) => e.gherkinDocument).map((e) => e.gherkinDocument);
const sources = envelopes.filter((e) => e.source).map((e) => e.source);
const outline = (doc) => {
  const feature = doc.feature;
  const flat = [];
  const visit = (children, rule) => {
    for (const c of children) {
      if (c.background) flat.push(["background", c.background.name, c.background.location.line, c.background.steps.map((s) => [s.keyword, s.text, s.location.line, s.keywordType])]);
      if (c.scenario) {
        const s = c.scenario;
        flat.push([
          "scenario", s.name, s.location.line, rule,
          s.tags.map((t) => [t.name, t.location.line]),
          s.steps.map((x) => [x.keyword, x.text, x.location.line, x.keywordType, !!x.docString, x.dataTable?.rows.length ?? 0]),
          s.examples.map((e) => [e.name, e.location.line, e.tags.map((t) => [t.name, t.location.line]), e.tableHeader?.location.line, e.tableBody.map((r) => r.location.line)]),
        ]);
      }
      if (c.rule) visit(c.rule.children, c.rule.name);
    }
  };
  visit(feature.children, null);
  return { name: feature.name, line: feature.location.line, language: feature.language, tags: feature.tags.map((t) => [t.name, t.location.line]), flat };
};
const referencePickles = [];
for (const src of sources) {
  const parser = new Parser(new AstBuilder(IdGenerator.incrementing()), new GherkinClassicTokenMatcher());
  const ref = parser.parse(src.data);
  ref.uri = src.uri;
  const mine = docs.find((d) => d.uri === src.uri);
  assert.ok(mine, `gherkinDocument for ${src.uri}`);
  assert.deepEqual(outline(mine), outline(ref), `gherkinDocument of ${src.uri} differs from @cucumber/gherkin`);
  referencePickles.push(...compile(ref, src.uri, IdGenerator.incrementing()));
}
const shape = (p) => ({
  uri: p.uri, name: p.name, language: p.language,
  tags: p.tags.map((t) => t.name),
  steps: p.steps.map((s) => [s.text, s.type, s.argument ? Object.keys(s.argument)[0] : null]),
});
const mine = pickles.map(shape).sort((a, b) => (a.uri + a.name).localeCompare(b.uri + b.name));
const theirs = referencePickles.map(shape).sort((a, b) => (a.uri + a.name).localeCompare(b.uri + b.name));
// Only the Scenarios Hunt ran (a tag filter drops some).
const ran = new Set(mine.map((p) => p.uri + p.name));
assert.deepEqual(mine, theirs.filter((p) => ran.has(p.uri + p.name)), "pickles differ from @cucumber/gherkin");
// Each pickle's AST references point at real nodes.
const astIds = new Set();
const collect = (o) => {
  if (Array.isArray(o)) o.forEach(collect);
  else if (o && typeof o === "object") {
    if (typeof o.id === "string") astIds.add(o.id);
    Object.values(o).forEach(collect);
  }
};
docs.forEach(collect);
for (const p of pickles) {
  for (const id of [...p.astNodeIds, ...p.steps.flatMap((s) => s.astNodeIds), ...p.tags.map((t) => t.astNodeId)]) {
    assert.ok(astIds.has(id), `pickle ${p.name} refers to unknown AST node ${id}`);
  }
}
console.log(`gherkin: ${docs.length} documents and ${pickles.length} pickles agree with @cucumber/gherkin`);

// 4. The HTML formatter renders it.
import { createRequire } from "node:module";
import { Readable } from "node:stream";
import { pipeline } from "node:stream/promises";
const require = createRequire(import.meta.url);
const { CucumberHtmlStream } = await import("@cucumber/html-formatter");
const dist = require.resolve("@cucumber/html-formatter/package.json").replace("package.json", "dist/");
let htmlOut = "";
await pipeline(
  Readable.from(envelopes),
  new CucumberHtmlStream(dist + "main.css", dist + "main.js"),
  async (source) => {
    for await (const chunk of source) htmlOut += chunk;
  },
);
assert.ok(htmlOut.includes("<html") && htmlOut.length > 10_000);
console.log(`html-formatter: rendered ${htmlOut.length} bytes`);
