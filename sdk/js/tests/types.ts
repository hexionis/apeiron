// Only compiled, never run: what the types must allow and refuse.

import { Repository, call, type EntryInfo } from "../index.js";

export async function allowed(repo: Repository): Promise<string> {
  const entries: EntryInfo[] = repo.call("list", { snapshot: "main" });
  const size: number | null | undefined = entries[0]?.size;
  repo.call("info");
  call("plugins");
  using job = repo.start("backup", { source: "/src", ref: "main" });
  for await (const progress of job.watch({ interval: 50 })) console.log(progress.phase, size);
  return (await job.wait({ timeout: 1000 })).snapshot;
}

export function refused(repo: Repository) {
  // @ts-expect-error: no such operation
  repo.call("lst", { snapshot: "main" });
  // @ts-expect-error: a request is missing
  repo.call("list");
  // @ts-expect-error: no such field
  repo.call("list", { snapshot: "main", pth: "" });
  // @ts-expect-error: a long operation has to be started
  repo.call("backup", { source: "/src", ref: "main" });
  // @ts-expect-error: `list` needs a repository
  call("list", { snapshot: "main" });
}
