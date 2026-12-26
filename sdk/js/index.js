// The Node.js SDK of Apeiron: a thin layer over its C ABI (docs/SDK.md).
// The types, with what each function does, are in index.d.ts.

import { existsSync } from "node:fs";
import { resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import koffi from "koffi";

// The ABI version this SDK is written for (SDK.md §2).
const ABI_MAJOR = 0;
const ABI_MINOR = 2;
const PENDING = -1;

export class ApeironError extends Error {
  constructor({ code, kind, message, path }) {
    super(message);
    this.name = new.target.name;
    this.code = code;
    this.kind = kind;
    this.path = path ?? null;
  }
}
export class IoError extends ApeironError {}
export class NotFoundError extends ApeironError {}
export class AlreadyExistsError extends ApeironError {}
export class InvalidInputError extends ApeironError {}
export class AmbiguousError extends ApeironError {}
export class CorruptError extends ApeironError {}
export class LockedError extends ApeironError {}
export class ConflictError extends ApeironError {}
export class CancelledError extends ApeironError {}
export class UnsupportedError extends ApeironError {}
export class InternalError extends ApeironError {}
export class PasswordError extends ApeironError {}

const ERRORS = {
  io: IoError,
  not_found: NotFoundError,
  already_exists: AlreadyExistsError,
  invalid_input: InvalidInputError,
  ambiguous: AmbiguousError,
  corrupt: CorruptError,
  locked: LockedError,
  conflict: ConflictError,
  cancelled: CancelledError,
  unsupported: UnsupportedError,
  internal: InternalError,
  key: PasswordError,
};

let loaded;

/** Loads the native library once: from APEIRON_LIB, next to this file, or
 * from the system's library path. */
function library() {
  if (loaded) return loaded;
  const file =
    { win32: "apeiron.dll", darwin: "libapeiron.dylib" }[process.platform] ?? "libapeiron.so";
  const beside = fileURLToPath(new URL(file, import.meta.url));
  const path = process.env.APEIRON_LIB
    ? resolve(process.env.APEIRON_LIB)
    : existsSync(beside)
      ? beside
      : file;
  let lib;
  try {
    lib = koffi.load(path);
  } catch (cause) {
    throw new Error(`the Apeiron library was not loaded; set APEIRON_LIB to the path of ${file}`, {
      cause,
    });
  }
  const version = lib.func("uint32_t apeiron_abi_version()")();
  const [major, minor] = [version >>> 16, version & 0xffff];
  if (major !== ABI_MAJOR || minor < ABI_MINOR) {
    throw new Error(
      `the Apeiron library at ${path} has ABI ${major}.${minor}; ` +
        `this SDK needs ${ABI_MAJOR}.${ABI_MINOR} or a later ${ABI_MAJOR}.x`,
    );
  }
  for (const name of ["repo", "job", "reader", "writer"]) koffi.opaque(`apeiron_${name}`);
  // A string the library gives is copied, then freed by the library.
  koffi.disposable("apeiron_text", "str", lib.func("void apeiron_string_free(void *s)"));
  const functions = { last_error: lib.func("const char *apeiron_last_error()") };
  for (const [name, args] of Object.entries({
    repo_init: "const char *path, _Out_ apeiron_repo **out",
    repo_init_encrypted:
      "const char *path, const char *password, _Out_ apeiron_repo **out, _Out_ apeiron_text *key",
    repo_open: "const char *path, _Out_ apeiron_repo **out",
    repo_unlock: "const char *path, const char *secret, _Out_ apeiron_repo **out",
    call: "apeiron_repo *repo, const char *operation, const char *request, _Out_ apeiron_text *out",
    start: "apeiron_repo *repo, const char *operation, const char *request, _Out_ apeiron_job **out",
    job_progress: "apeiron_job *job, _Out_ apeiron_text *out",
    job_cancel: "apeiron_job *job",
    job_wait: "apeiron_job *job, int64_t timeout_ms, _Out_ apeiron_text *out",
    reader_open: "apeiron_repo *repo, const char *request, _Out_ apeiron_reader **out",
    reader_read:
      "apeiron_reader *reader, _Out_ uint8_t *buffer, uintptr_t capacity, _Out_ uintptr_t *read",
    writer_open: "apeiron_repo *repo, const char *request, _Out_ apeiron_writer **out",
    writer_write: "apeiron_writer *writer, const uint8_t *data, uintptr_t length",
    writer_finish: "apeiron_writer *writer, _Out_ apeiron_text *out",
  })) {
    functions[name] = lib.func(`int32_t apeiron_${name}(${args})`);
  }
  for (const name of ["repo", "job", "reader", "writer"]) {
    functions[`${name}_free`] = lib.func(`void apeiron_${name}_free(apeiron_${name} *handle)`);
  }
  loaded = functions;
  return loaded;
}

/** Runs a function of the library whose last argument is an output, and gives
 * that output, or undefined when a job is still running. Every call is made on
 * the thread of JavaScript: the library keeps the error of each thread. */
function run(name, ...args) {
  const lib = library();
  const out = [null];
  const code = lib[name](...args, out);
  if (code === PENDING) return undefined;
  check(code);
  return out[0];
}

function check(code) {
  if (code === 0) return;
  const last = library().last_error();
  const error = last ? JSON.parse(last) : { kind: "internal", message: "unknown error" };
  throw new (ERRORS[error.kind] ?? ApeironError)({ ...error, code });
}

/** Something of the library that must be freed. */
class Handle {
  #raw;
  #kind;

  constructor(kind, raw) {
    this.#kind = kind;
    this.#raw = raw;
  }

  get raw() {
    if (this.#raw === null) {
      throw new InvalidInputError({
        code: 4,
        kind: "invalid_input",
        message: `the ${this.#kind} is closed`,
      });
    }
    return this.#raw;
  }

  free() {
    if (this.#raw === null) return;
    library()[`${this.#kind}_free`](this.#raw);
    this.#raw = null;
  }
}

function start(repo, operation, request) {
  return new Job(run("start", repo, operation, JSON.stringify(request)));
}

export function call(operation, request = {}) {
  return JSON.parse(run("call", null, operation, JSON.stringify(request)));
}

export function clone(request) {
  return start(null, "clone", request);
}

export class Job {
  #handle;
  #ended;

  constructor(raw) {
    this.#handle = new Handle("job", raw);
  }

  progress() {
    return JSON.parse(run("job_progress", this.#handle.raw));
  }

  cancel() {
    check(library().job_cancel(this.#handle.raw));
  }

  /** Whether the job ended. Its result or error is given once, so it is kept. */
  #poll() {
    if (this.#ended) return true;
    const raw = this.#handle.raw;
    try {
      const result = run("job_wait", raw, 0);
      if (result === undefined) return false;
      this.#ended = { result: JSON.parse(result) };
    } catch (error) {
      this.#ended = { error };
    }
    return true;
  }

  #outcome() {
    if (this.#ended.error) throw this.#ended.error;
    return this.#ended.result;
  }

  /** Looks often at first, so that a short job is not made longer, and gives
   * whether the job ended before `until`. */
  async #end(until, signal) {
    for (let pause = 1; !this.#poll(); pause = Math.min(pause * 2, 50)) {
      const left = until - performance.now();
      if (left <= 0) return false;
      try {
        await sleep(Math.min(pause, left), undefined, { signal });
      } catch (error) {
        this.cancel();
        throw signal.reason ?? error;
      }
    }
    return true;
  }

  async wait({ timeout = Infinity, signal } = {}) {
    if (await this.#end(performance.now() + timeout, signal)) return this.#outcome();
    throw new DOMException("the job is still running", "TimeoutError");
  }

  async *watch({ interval = 200, signal } = {}) {
    do {
      yield this.progress();
    } while (!(await this.#end(performance.now() + interval, signal)));
    this.#outcome();
  }

  close() {
    this.#handle.free();
  }
}

export class FileReader {
  #handle;

  constructor(raw) {
    this.#handle = new Handle("reader", raw);
  }

  read(buffer) {
    const raw = this.#handle.raw;
    return buffer.byteLength === 0
      ? 0
      : Number(run("reader_read", raw, buffer, buffer.byteLength));
  }

  *[Symbol.iterator]() {
    for (;;) {
      const chunk = Buffer.allocUnsafeSlow(256 * 1024);
      const length = this.read(chunk);
      if (length === 0) return;
      yield chunk.subarray(0, length);
    }
  }

  close() {
    this.#handle.free();
  }
}

export class FileWriter {
  #handle;

  constructor(raw) {
    this.#handle = new Handle("writer", raw);
  }

  write(data) {
    const bytes = typeof data === "string" ? Buffer.from(data) : data;
    const raw = this.#handle.raw;
    if (bytes.byteLength > 0) check(library().writer_write(raw, bytes, bytes.byteLength));
  }

  finish() {
    return JSON.parse(run("writer_finish", this.#handle.raw));
  }

  close() {
    this.#handle.free();
  }
}

export class Repository {
  #handle;

  constructor(raw) {
    this.#handle = new Handle("repo", raw);
  }

  static init(path) {
    return new Repository(run("repo_init", path));
  }

  static initEncrypted(path, password) {
    const repo = [null];
    const recoveryKey = run("repo_init_encrypted", path, password, repo);
    return { repo: new Repository(repo[0]), recoveryKey };
  }

  static open(path, password) {
    return new Repository(
      password === undefined ? run("repo_open", path) : run("repo_unlock", path, password),
    );
  }

  call(operation, request = {}) {
    return JSON.parse(run("call", this.#handle.raw, operation, JSON.stringify(request)));
  }

  start(operation, request = {}) {
    return start(this.#handle.raw, operation, request);
  }

  openFile(request) {
    return new FileReader(run("reader_open", this.#handle.raw, JSON.stringify(request)));
  }

  addFile(request) {
    return new FileWriter(run("writer_open", this.#handle.raw, JSON.stringify(request)));
  }

  close() {
    this.#handle.free();
  }
}

// `using` closes them. Node.js 22 has the symbol but not the syntax.
for (const type of [Repository, Job, FileReader, FileWriter]) {
  type.prototype[Symbol.dispose] = type.prototype.close;
}
