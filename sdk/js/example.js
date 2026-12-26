// Backs up a folder into a new repository, then prints what is in it.
// Usage: node example.js <new repository> <folder>

import { Repository } from "./index.js";

const [path, folder] = process.argv.slice(2);
const repo = Repository.init(path);
const job = repo.start("backup", { source: folder, ref: "main" });
for await (const progress of job.watch()) console.log(progress.phase, progress.items_done);
console.log("snapshot", (await job.wait()).snapshot);
job.close();

for (const entry of repo.call("list", { snapshot: "main" })) console.log(entry.kind, entry.name);
repo.close();
