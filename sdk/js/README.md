> **Türkçe:** [README.tr.md](README.tr.md)

# Apeiron for JavaScript and TypeScript

A thin layer over the C ABI of Apeiron ([docs/SDK.md](../../docs/SDK.md)) for Node.js 22 and later; it does not run in a browser. It calls the library with [Koffi](https://koffi.dev), and its types know the request and the result of every operation.

It is not on npm. Build the library with `cargo build --release -p apeiron-ffi-rs`, run `npm install` in this folder, then add the folder to a program with `npm install /path/to/apeiron/sdk/js`. Point `APEIRON_LIB` at `target/release/libapeiron.so` (`libapeiron.dylib` on macOS, `apeiron.dll` on Windows), or copy the file next to `index.js`.

```js
import { Repository } from "apeiron";

const repo = Repository.open("/mnt/backup/apeiron");
const job = repo.start("backup", { source: "/home/ada/Documents", ref: "main" });
for await (const progress of job.watch()) console.log(progress.phase, progress.items_done);
console.log((await job.wait()).snapshot);
job.close();
repo.close();
```

Close what you open; `using` does it where the language has it. A long operation runs beside JavaScript, while `call`, reading and writing hold the program until they return, like `readFileSync`; a server can do them in a worker thread.

[example.js](example.js) is a whole program. Tests: `APEIRON_LIB=… npm test`. The types in `types.d.ts` are written by `sdk/generate.py`.
