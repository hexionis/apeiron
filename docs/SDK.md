> **Türkçe:** [SDK.tr.md](SDK.tr.md)

# Apeiron C ABI and SDKs

> **Status: In progress.** Stage 3 work item 4 ([ROADMAP.md](ROADMAP.md) §5) is done: the C ABI, the Python SDK and the shared conformance suite. The JSON schemas, file content as a stream and the C++, Go, JavaScript/TypeScript, C# and Java/Kotlin SDKs are done; Swift and Zig are not planned. The decisions behind it are ADR-015, ADR-016, ADR-024, ADR-064 and ADR-065 ([DECISIONS.md](DECISIONS.md)).

Apeiron is used from many languages through one C interface (the C ABI). Every SDK is a thin layer over that interface; none of them re-implements Apeiron's logic. That way the same operation gives the same result in every language.

## 1. Layers

```mermaid
flowchart TB
    PY["Python SDK"]
    CPP["C++ SDK"]
    GO["Go SDK"]
    JS["JS/TS SDK"]
    CS["C# SDK"]
    JVM["Java/Kotlin SDK"]
    ABI["C ABI<br/>apeiron-ffi · libapeiron"]
    API["Rust API<br/>apeiron"]
    PY --> ABI
    CPP --> ABI
    GO --> ABI
    JS --> ABI
    CS --> ABI
    JVM --> ABI
    ABI --> API
```

| Part | Role | Status |
| --- | --- | --- |
| `apeiron-ffi` | Builds `libapeiron` (shared and static library); its C header is `crates/apeiron-ffi/include/apeiron.h` | Done |
| Python SDK | `sdk/python`, over the C ABI with `ctypes` | Done |
| C++ SDK | `sdk/cpp`, one header over the C ABI, for C++17 | Done |
| Go SDK | `sdk/go`, over the C ABI with cgo | Done |
| JavaScript/TypeScript SDK | `sdk/js`, over the C ABI with Koffi, for Node.js 22 and later | Done |
| C# SDK | `sdk/csharp`, over the C ABI with P/Invoke, for .NET 10 and later | Done |
| Java/Kotlin SDK | `sdk/java`, over the C ABI with Java's foreign function interface, for Java 22 and later | Done |
| Conformance suite | `sdk/conformance`, run through the C ABI from Rust and through every SDK (section 6) | Done |
| JSON schemas | `sdk/schema/apeiron.schema.json`: machine-readable description of every request, result, progress and error value (section 3) | Done |

## 2. C ABI design

The ABI is deliberately small: a handful of functions that never change, while the operations and their values are described as JSON ([ADR-015](DECISIONS.md#adr-015-json-values-at-the-c-abi-boundary)).

| Rule | Description |
| --- | --- |
| Names | Every symbol starts with `apeiron_`; types are opaque structs (`apeiron_repo`, `apeiron_job`) |
| Status codes | Every function returns an `int32_t`: `0` for success, otherwise the error code of [API.md](API.md) §8.6. `-1` (`APEIRON_PENDING`) means "not finished yet" |
| Error details | After a failure, `apeiron_last_error()` returns the error of the calling thread as JSON: code, kind, message, path. The string belongs to the library and stays valid until the next failed call on that thread |
| Values as JSON | Requests and results are UTF-8 JSON strings in the form of [API.md](API.md) §8.7; a NULL request means `{}` |
| Input strings | `const char*`, NUL-terminated UTF-8, borrowed only for the duration of the call; NULL or invalid UTF-8 is the error `invalid_input` |
| Output strings | Written to a `char**` out-parameter; owned by the caller and freed with `apeiron_string_free`. An out-parameter is NULL whenever the call fails |
| Handles | Created by the `_init`, `_open`, `_unlock` and `_start` functions and released with the matching `_free` function; using a freed handle is not allowed, freeing NULL is |
| Threads | Repository handles can be used from several threads at once; a job, reader or writer handle from one thread at a time |
| No panics | A panic inside Apeiron never crosses the boundary; it becomes error code 11 (`Internal`) |
| Version check | `apeiron_abi_version()` returns the ABI version, now 0.2; an SDK refuses a library with another major version or an older minor version |

### 2.1 Functions

| Function | What it does |
| --- | --- |
| `apeiron_abi_version()` | ABI version as `major << 16 \| minor` |
| `apeiron_repo_init(path, &repo)` | Creates a repository and opens it |
| `apeiron_repo_init_encrypted(path, password, &repo, &recovery_key)` | Creates an encrypted repository, opens it and returns its recovery key |
| `apeiron_repo_open(path, &repo)` | Opens a repository |
| `apeiron_repo_unlock(path, secret, &repo)` | Opens a repository with a password or the recovery key |
| `apeiron_repo_free(repo)` | Closes a repository handle |
| `apeiron_call(repo, operation, request_json, &result_json)` | Runs a short operation: `info`, `resolve`, `log`, `list`, `list_page`, `diff`, `diff_text`, `preview`, `duplicates`, `refs`, `reflog`, `operations`, `reviews`, `review`, `open_review`, `note_review`, `merge_review`, `create_ref`, `delete_ref`, `merge`, `cherry_pick`, `rebase`, `prune`, `repair`, `keys`, `add_password`, `add_recovery_key`, `remove_key`, `remotes`, `add_remote`, `remove_remote`, `retention`, `add_retention`, `holds`, `add_hold`, `lift_hold`, `review_rules`, `require_review`, `policy`, `set_policy`; with or without a `repo`: `conflicts`, `resolve_conflict`, `plugins`, `plugin_add`, `plugin_remove`, `plugin_settings`, `store_plugins`, `install_plugin`, `saved_searches`, `save_search`, `forget_search` |
| `apeiron_start(repo, operation, request_json, &job)` | Starts a long operation: `backup`, `restore`, `export`, `import_archive`, `verify`, `gc`, `gc_remote`, `push`, `pull`, `push_all`, `pull_all`, `report`, `repair_from`, `restore_test`, `search`, `sync`, `switch`, `git_import`, `git_export`, and `clone` with a NULL `repo` |
| `apeiron_job_progress(job, &progress_json)` | Reads the current progress |
| `apeiron_job_cancel(job)` | Asks the job to stop |
| `apeiron_job_wait(job, timeout_ms, &result_json)` | Waits for the result; returns `APEIRON_PENDING` if the timeout passes first (a negative timeout waits without limit). The result or the job's error is given once |
| `apeiron_job_free(job)` | Releases a job; a running job is cancelled first |
| `apeiron_reader_open(repo, request_json, &reader)` | Opens a file of a snapshot for reading (section 2.3) |
| `apeiron_reader_read(reader, buffer, capacity, &read)` | Reads the next bytes; `read` is 0 at the end of the file |
| `apeiron_reader_free(reader)` | Releases a reader |
| `apeiron_writer_open(repo, request_json, &writer)` | Starts adding a file to a backup (section 2.3) |
| `apeiron_writer_write(writer, data, length)` | Adds bytes to the file |
| `apeiron_writer_finish(writer, &result_json)` | Ends the file and stores it as a new snapshot |
| `apeiron_writer_free(writer)` | Releases a writer; if it was not finished, nothing is stored |
| `apeiron_last_error()` | Error of the last failed call on this thread, as JSON |
| `apeiron_string_free(s)` | Frees a string returned by the library |

The request of an operation is the request of [API.md](API.md) §8.3 as JSON. Operations that take plain values use these fields: `resolve` `{"spec"}`, `reflog` and `remove_remote` `{"name"}`, `operations` `{"limit"}` (all when absent), `review` `{"id"}`, `add_password` `{"password"}`, `remove_key` `{"id"}`, `add_remote` `{"name", "url"}`, `plugins` `{"dir"}`, `plugin_add` `{"file", "allow", "dir"}`, `plugin_settings` `{"name", "text", "dir"}`, `plugin_remove` `{"name", "dir"}`, `store_plugins` `{"store"}`, `install_plugin` `{"name", "store", "allow", "dir"}`, `add_retention` `{"refs", "days"}`, `add_hold` `{"refs", "reason"}`, `lift_hold` `{"id", "reason"}`, `require_review` `{"refs", "approvals", "author"}`, `conflicts` `{"folder"}`, `resolve_conflict` `{"folder", "copy", "keep"}`, `saved_searches` `{"file"}`, `save_search` `{"name", "file"}` with the fields of `search`, `forget_search` `{"name", "file"}`, where `dir` and `file` may be left out for the user's plugin folder and searches file; the others take `{}`. An unknown operation is the error `unsupported`.

The header is generated from the Rust code with `cbindgen`; a test fails when the checked-in header differs, so it can never drift from the library.

### 2.2 Example in C

`sdk/c/example.c` backs up a folder and lists the snapshot; CI builds and runs it on Linux and macOS. Its core:

```c
apeiron_repo *repo = NULL;
if (apeiron_repo_open("/mnt/backup/apeiron", &repo) != 0) {
    fprintf(stderr, "%s\n", apeiron_last_error());
    return 1;
}
apeiron_job *job = NULL;
apeiron_start(repo, "backup",
              "{\"source\": \"/home/ada/Documents\", \"ref\": \"main\"}", &job);
char *result = NULL;
while (apeiron_job_wait(job, 200, &result) == APEIRON_PENDING) {
    char *progress = NULL;
    apeiron_job_progress(job, &progress);
    puts(progress);
    apeiron_string_free(progress);
}
puts(result);
apeiron_string_free(result);
apeiron_job_free(job);
apeiron_repo_free(repo);
```

### 2.3 File content as a stream

Most operations work on paths. These functions pass the bytes of one file through the ABI, a piece at a time, with memory use independent of the size of the file ([ADR-045](DECISIONS.md#adr-045-the-c-abi-reads-without-a-thread-and-writes-with-one)). The values are in the section `streams` of the schema.

| Reader | Writer |
| --- | --- |
| Request `{"snapshot", "path"}` | Request `{"ref", "folder", "name", "message", "host"}`; a taken name gets ` (2)`, as in [SHARE.md](SHARE.md) §7 |
| A missing file, a folder or a link fails when opening | A bad name or ref fails when opening |
| Each chunk is checked before any of it is given | The result of `finish` is the snapshot, the path and the size |
| After a failure every later read fails too, so a file with a hole in it never looks whole | After a failure every later call fails too; only `finish` stores anything, and freeing the writer without it stores nothing |
| Holds no lock while it waits, so the repository stays free | Other writes to the repository wait until it is finished or freed: the thread holding a writer must not start one in between, or it waits for itself |
| A `gc` that removes the snapshot meanwhile makes a later read fail, never give wrong bytes | Nothing is lost by a crash before `finish`: the ref has not moved |

In Python, `repo.open_file(snapshot, path)` is a file object, and `repo.add_file(ref, name)` a `with` block that stores the file when it ends and nothing when an exception leaves it.

## 3. Schemas

`sdk/schema/apeiron.schema.json` describes every value that crosses the ABI, as JSON Schema generated from the Rust types and checked into the repository, so that SDKs can generate typed classes instead of writing them by hand (`sdk/generate.py` writes those of Go, TypeScript, C# and Java, and CI fails when they are out of date): for each operation in `operations`, whether it is `long` and its `request` and `result`, then `progress` and `error`, with the types in `$defs`. A test fails when the file differs from the types (`APEIRON_BLESS=1 cargo test -p apeiron-ffi-rs` writes it anew), and the conformance suite checks every request, result and error it meets against it. A schema change that is not additive raises the minor version of the API before 1.0 and the major version after it ([API.md](API.md) §6).

## 4. SDK rules

| Rule | Description |
| --- | --- |
| No logic of their own | An SDK only converts values and calls the C ABI |
| Idiomatic | Each SDK follows its language's habits: exceptions per error kind in Python and C++, context managers in Python, RAII in C++; error values for `errors.Is` and a `context` in Go; exceptions, promises and an `AbortSignal` in JavaScript; `using`, `Task` and a `CancellationToken` in C#; an exception class per kind and `try` with resources in Java |
| Typed | Requests and results have types generated from the schemas; as exceptions, Python returns records read by attribute or key, and C++ gives JSON text ([ADR-046](DECISIONS.md#adr-046-the-c-sdk-is-one-header-and-passes-json-as-text)) |
| Jobs | Every SDK offers `progress()`, `cancel()` and `wait()` with a timeout, plus a convenience that reports progress through the language's own mechanism (iterator, callback, event) on top of polling |
| Packaging | The program and the library are built and installed with Cargo; the owner chose this over Python wheels (2026-11-06). The Python, JavaScript, C# and Java SDKs find the library through `APEIRON_LIB`; Go is linked with it. No SDK is in a package registry |
| Same tests | Every SDK passes the shared conformance suite (section 6) |

## 5. SDK waves

| Wave | Languages | Status |
| --- | --- | --- |
| First | Rust (the `apeiron` crate itself), C (the ABI), Python | Done |
| First | C++ | Done |
| Next | Go, JavaScript/TypeScript, C#, Java/Kotlin | Done |
| None | Swift, Zig | Not planned: the owner left them out (2026-12-26) |

### 5.1 Example in Python

```python
import apeiron

with apeiron.Repository.open("/mnt/backup/apeiron") as repo:
    job = repo.backup("/home/ada/Documents", ref="main")
    for progress in job.watch(interval=0.2):
        print(progress.items_done, progress.bytes_done)
    report = job.result()
    print(report.snapshot)
```

Every operation has a method with the same name (`repo.search("*.pdf", history=True)` returns a job), and `repo.call(name, **request)` and `repo.start(name, **request)` reach any operation by name. Errors are exceptions named after their kind, such as `apeiron.NotFoundError` and `apeiron.PasswordError`, all subclasses of `apeiron.ApeironError`. `sdk/python/README.md` shows how to point the SDK at the library.

### 5.2 Example in C++

```cpp
#include <apeiron.hpp>
#include <iostream>

int main() try {
    auto repo = apeiron::Repository::open("/mnt/backup/apeiron");
    auto job = repo.start("backup", R"({"source": "/home/ada/Documents", "ref": "main"})");
    std::cout << job.watch([](const std::string& progress) { std::cout << progress << "\n"; }) << "\n";

    auto writer = repo.add_file(R"({"ref": "main", "name": "note.txt"})");
    writer.write("hello");
    std::cout << writer.finish() << "\n";
} catch (const apeiron::NotFoundError& e) {
    std::cerr << "missing: " << e.what() << "\n";
}
```

Every operation is reached by name with `repo.call` and `repo.start`; `apeiron::json_string` quotes a string for a request. A second request for a job's result is `InternalError`, as at the C ABI.

### 5.3 Example in Go

```go
repo, err := apeiron.Open("/mnt/backup/apeiron")
if errors.Is(err, apeiron.ErrKey) {
	repo, err = apeiron.Unlock("/mnt/backup/apeiron", password)
}
if err != nil {
	return err
}
defer repo.Close()

job, err := repo.Backup(apeiron.BackupOptions{Source: "/home/ada/Documents", Ref: "main"})
if err != nil {
	return err
}
defer job.Close()
report, err := job.Watch(ctx, 200*time.Millisecond, func(p apeiron.Progress) {
	fmt.Println(p.ItemsDone, p.BytesDone)
})
```

Every operation is a method of its name with typed values, and those that need no repository are functions, such as `apeiron.Clone`; `repo.Call` and `repo.Start` reach any operation by name. In a request, a pointer is a field that may be left out. `job.Wait(ctx)` gives the result, again if asked again, and cancels the job when `ctx` ends first. A `FileReader` is an `io.Reader` and a `FileWriter` an `io.Writer`. `sdk/go/README.md` shows how to link the library.

### 5.4 Example in JavaScript and TypeScript

```ts
import { NotFoundError, Repository } from "apeiron";

const repo = Repository.open("/mnt/backup/apeiron");
const job = repo.start("backup", { source: "/home/ada/Documents", ref: "main" });
for await (const progress of job.watch()) console.log(progress.items_done, progress.bytes_done);
console.log((await job.wait()).snapshot);
job.close();

try {
  repo.call("list", { snapshot: "main", path: "missing" });
} catch (e) {
  if (e instanceof NotFoundError) console.error("missing:", e.path);
}
repo.close();
```

`call` and `start` take the name of an operation, and TypeScript knows its request and result. A long operation runs beside JavaScript; `call`, reading and writing return only when they are done, since the library keeps the error of a call for the thread that made it. `wait` takes a `timeout` and an `AbortSignal`, and can be called again. `Readable.from(repo.openFile(…))` is a stream. `sdk/js/README.md` shows how to point the SDK at the library.

### 5.5 Example in C#

```csharp
using Apeiron;

using var repo = Repository.Open("/mnt/backup/apeiron");
using var job = repo.Backup(new() { Source = "/home/ada/Documents", Ref = "main" });
var done = await job.WaitAsync(new Progress<Progress>(p => Console.WriteLine(p.ItemsDone)));
Console.WriteLine(done.Snapshot);

try
{
    repo.List(new() { Snapshot = "main", Path = "missing" });
}
catch (ApeironException e) when (e.Kind == ErrorKind.NotFound)
{
    Console.Error.WriteLine($"missing: {e.Path}");
}
```

Every operation is a method of its name with typed values; those that need no repository are static, such as `Repository.Clone`. `Call` and `Start` reach any operation by name and give a `JsonElement`. `Wait` holds the thread and takes a timeout; `WaitAsync` holds none, and cancels the job when its `CancellationToken` is cancelled. `OpenFile` and `AddFile` give a `Stream`. A value of an enumeration that a later library added is `Unknown`.

### 5.6 Example in Java and Kotlin

```java
try (var repo = Repository.open("/mnt/backup/apeiron");
        var job = repo.backup(new BackupOptions("/home/ada/Documents", "main").message("daily"))) {
    var done = job.watch(Duration.ofMillis(200), p -> System.out.println(p.itemsDone()));
    System.out.println(done.snapshot());
} catch (ApeironException.NotFound e) {
    System.err.println("missing: " + e.path());
}
```

```kotlin
Repository.open("/mnt/backup/apeiron").use { repo ->
    repo.backup(BackupOptions("/home/ada/Documents", "main")).use { job ->
        println(job.watch(Duration.ofMillis(200)) { println(it.itemsDone()) }.snapshot())
    }
}
```

A request takes in its constructor what it must have, and the rest from methods named after the fields. Every operation is a method of its name, `switch` being `switchTo`; those that need no repository are static. `await` takes a timeout, `watch` gives the progress to a function, and an interrupted thread leaves the job running. `openFile` gives an `InputStream` and `addFile` an `OutputStream`. An enumeration value that a later library added is null.

## 6. Conformance suite

| Part | Description | Status |
| --- | --- | --- |
| Scenarios | JSON files in `sdk/conformance` that list steps (write a file, open a repository, call or start an operation, read a file) with the expected result or error kind; an expected value matches when the result holds it | Done |
| Runners | The Rust runner calls the C functions directly; the Python, C++, Go, JavaScript, C# and Java runners go through their SDKs | Done |
| CI | All seven runners run every scenario on Linux, macOS and Windows; a difference between languages fails the build | Done |

## 7. Limits of the first version

| Limit | Plan |
| --- | --- |
| A stream adds a file or reads one; it cannot change a file in place or seek | Not planned: objects never change, and nothing has asked for seeking |
| No typed classes in Python, no wheels | Not planned; Python stays a thin layer used from a clone of the repository |
| JavaScript only in Node.js, not in a browser | Not planned: a browser cannot load the library; a page uses the web interface ([WEB.md](WEB.md)) |
| No Android or iPhone | Not planned: the library is not built for them |
| No remote mode | The same JSON values will be sent to the background service |
