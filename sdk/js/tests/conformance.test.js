// The shared scenarios (docs/SDK.md §6).

import assert from "node:assert/strict";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { ApeironError, Repository } from "../index.js";

const SCENARIOS = new URL("../../conformance/", import.meta.url);
const files = readdirSync(SCENARIOS).filter((name) => name.endsWith(".json"));

/** Whether `actual` has everything in `expected`: objects by key, lists
 * element by element with the same length, other values by equality. */
function holds(actual, expected) {
  if (Array.isArray(expected)) {
    return (
      Array.isArray(actual) &&
      actual.length === expected.length &&
      expected.every((e, i) => holds(actual[i], e))
    );
  }
  if (expected !== null && typeof expected === "object") {
    return (
      actual !== null &&
      typeof actual === "object" &&
      Object.entries(expected).every(([k, e]) => k in actual && holds(actual[k], e))
    );
  }
  return actual === expected;
}

async function run(step, tmp, repo) {
  if ("write" in step) {
    const path = join(tmp, step.write);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, step.text);
  } else if ("remove" in step) {
    unlinkSync(join(tmp, step.remove));
  } else if ("read" in step) {
    assert.equal(readFileSync(join(tmp, step.read), "utf8"), step.text);
  } else if ("init" in step) {
    const path = join(tmp, step.init);
    if (step.password === undefined) return { repo: Repository.init(path) };
    const made = Repository.initEncrypted(path, step.password);
    assert.ok(made.recoveryKey);
    return made;
  } else if ("open" in step) {
    return { repo: Repository.open(join(tmp, step.open), step.password) };
  } else if ("call" in step) {
    return { result: repo.call(step.call, step.request) };
  } else if ("start" in step) {
    const job = repo.start(step.start, step.request);
    try {
      return { result: await job.wait() };
    } finally {
      job.close();
    }
  } else {
    assert.fail("unknown step");
  }
  return {};
}

test("there are scenarios", () => assert.ok(files.length >= 4));

for (const file of files) {
  test(file, async () => {
    const tmp = mkdtempSync(join(tmpdir(), "apeiron-"));
    const { steps } = JSON.parse(readFileSync(new URL(file, SCENARIOS), "utf8"), (_, value) =>
      typeof value === "string" ? value.replaceAll("$TMP", () => tmp) : value,
    );
    let repo;
    try {
      for (const [i, step] of steps.entries()) {
        const at = `step ${i + 1}: ${JSON.stringify(step)}`;
        let done;
        try {
          done = await run(step, tmp, repo);
        } catch (e) {
          if (!(e instanceof ApeironError)) throw e;
          assert.equal(e.kind, step.error, `${at}: ${e.message}`);
          continue;
        }
        assert.ok(!("error" in step), `${at}: expected an error`);
        if (done.repo) {
          repo?.close();
          repo = done.repo;
        }
        if ("expect" in step) {
          assert.ok(holds(done.result, step.expect), `${at}\ngot ${JSON.stringify(done.result)}`);
        }
      }
    } finally {
      repo?.close();
      rmSync(tmp, { recursive: true });
    }
  });
}
