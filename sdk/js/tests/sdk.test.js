import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Readable } from "node:stream";
import { buffer } from "node:stream/consumers";
import { test } from "node:test";
import * as apeiron from "../index.js";

/** A repository and a folder with one file, gone after the test. */
function setup(t) {
  const dir = mkdtempSync(join(tmpdir(), "apeiron-"));
  const source = join(dir, "src");
  mkdirSync(source);
  writeFileSync(join(source, "a.txt"), "hello");
  const repo = apeiron.Repository.init(join(dir, "repo"));
  t.after(() => {
    repo.close();
    rmSync(dir, { recursive: true });
  });
  return { repo, source, dir };
}

test("operations give their results", async (t) => {
  const { repo, source, dir } = setup(t);
  const job = repo.start("backup", { source, ref: "main" });
  const done = await job.wait();
  assert.equal(done.files, 1);
  assert.deepEqual(await job.wait(), done);
  job.close();
  const [entry] = repo.call("list", { snapshot: "main" });
  assert.equal(entry.name, "a.txt");
  assert.equal(entry.size, 5);
  assert.equal(repo.call("delete_ref", { name: "main", expected: done.snapshot }), null);
  assert.deepEqual(apeiron.call("plugins", { dir }), []);
});

test("each kind of error has a class", async (t) => {
  const { repo, source } = setup(t);
  assert.throws(
    () => repo.call("resolve", { spec: "main" }),
    (e) =>
      e instanceof apeiron.NotFoundError &&
      e instanceof apeiron.ApeironError &&
      e.name === "NotFoundError" &&
      e.kind === "not_found" &&
      e.code > 0 &&
      e.message !== "",
  );
  const job = repo.start("backup", { source: `${source}-missing`, ref: "main" });
  await assert.rejects(job.wait(), apeiron.NotFoundError);
  await assert.rejects(job.wait(), apeiron.NotFoundError);
  await assert.rejects(async () => {
    for await (const _ of job.watch());
  }, apeiron.NotFoundError);
  job.close();
  job.close();
  assert.throws(() => job.progress(), apeiron.InvalidInputError);
  repo.close();
  assert.throws(() => repo.call("info"), apeiron.InvalidInputError);
});

test("a job shows its progress, waits with a limit and stops", async (t) => {
  const { repo, source } = setup(t);
  const watched = repo.start("backup", { source, ref: "main" });
  let shown = 0;
  for await (const progress of watched.watch({ interval: 1 })) {
    assert.ok(progress.phase);
    shown++;
  }
  assert.ok(shown > 0);
  assert.equal((await watched.wait()).files, 1);
  watched.close();

  // The writer holds the repository, so the backup cannot end before it.
  const writer = repo.addFile({ ref: "other", name: "x" });
  const held = repo.start("backup", { source, ref: "main", reread: true });
  await assert.rejects(held.wait({ timeout: 30 }), { name: "TimeoutError" });
  const reason = new Error("enough");
  await assert.rejects(held.wait({ signal: AbortSignal.abort(reason) }), reason);
  writer.close();
  await assert.rejects(held.wait(), apeiron.CancelledError);
  held[Symbol.dispose]();
});

test("files are streams", async (t) => {
  const { repo } = setup(t);
  const content = Buffer.alloc(3_200_000, "0123456789abcdef");
  const writer = repo.addFile({ ref: "main", folder: "in", name: "big.bin" });
  for (let at = 0; at < content.length; at += 1_000_000) {
    writer.write(content.subarray(at, at + 1_000_000));
  }
  writer.write("");
  writer.write("ğüş");
  assert.equal(writer.finish().size, content.length + 6);
  writer.close();
  // Closed before `finish`, it stores nothing.
  const half = repo.addFile({ ref: "main", folder: "in", name: "half.bin" });
  half.write("x");
  half.close();
  assert.throws(() => half.write("x"), apeiron.InvalidInputError);

  const reader = repo.openFile({ snapshot: "main", path: "in/big.bin" });
  const first = Buffer.alloc(10);
  assert.equal(reader.read(first), 10);
  assert.equal(first.toString(), "0123456789");
  const rest = await buffer(Readable.from(reader));
  assert.ok(rest.equals(Buffer.concat([content.subarray(10), Buffer.from("ğüş")])));
  assert.equal(reader.read(first), 0);
  reader.close();
  assert.throws(
    () => repo.openFile({ snapshot: "main", path: "in/half.bin" }),
    apeiron.NotFoundError,
  );
});
