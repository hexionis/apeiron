// The Node.js SDK of Apeiron: a thin layer over its C ABI (docs/SDK.md).

import type {
  AddFileOptions,
  AddFileOutcome,
  Calls,
  CloneReport,
  CloneRequest,
  ErrorKind,
  GlobalCall,
  Jobs,
  ListRequest,
  NoRequest,
  Progress,
} from "./types.d.ts";

export type * from "./types.d.ts";

/** The request of an operation; left out when every part of it may be. */
type Asked<Request> = Request extends NoRequest
  ? [request?: NoRequest]
  : {} extends Request
    ? [request?: Request]
    : [request: Request];

/** Any error from Apeiron. */
export class ApeironError extends Error {
  /** The stable number of the error (docs/API.md §8.6). */
  readonly code: number;
  readonly kind: ErrorKind;
  /** The path it is about. */
  readonly path: string | null;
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
/** The repository is encrypted, and the password or recovery key is missing or wrong. */
export class PasswordError extends ApeironError {}

/** Runs a short operation that needs no repository, such as `plugins`. */
export function call<Name extends GlobalCall>(
  operation: Name,
  ...request: Asked<Calls[Name]["request"]>
): Calls[Name]["result"];

/** Makes a new repository from a remote copy. */
export function clone(request: CloneRequest): Job<CloneReport>;

/** An open repository. */
export class Repository {
  private constructor();

  /** Creates a repository in a new or empty folder and opens it. */
  static init(path: string): Repository;
  /** Creates an encrypted repository; its recovery key is to be shown to the user once. */
  static initEncrypted(path: string, password: string): { repo: Repository; recoveryKey: string };
  /** Opens a repository; an encrypted one needs its password or recovery key. */
  static open(path: string, password?: string): Repository;

  /** Runs a short operation (docs/SDK.md §2.1). Nothing else runs meanwhile, as with `readFileSync`. */
  call<Name extends Exclude<keyof Calls, GlobalCall>>(
    operation: Name,
    ...request: Asked<Calls[Name]["request"]>
  ): Calls[Name]["result"];
  /** Starts a long operation, which runs beside JavaScript. */
  start<Name extends Exclude<keyof Jobs, "clone">>(
    operation: Name,
    ...request: Asked<Jobs[Name]["request"]>
  ): Job<Jobs[Name]["result"]>;

  /** Opens a file of a snapshot for reading (docs/SDK.md §2.3). */
  openFile(request: ListRequest): FileReader;
  /** Starts adding a file to a backup, as a new snapshot of its ref. */
  addFile(request: AddFileOptions): FileWriter;

  /** Closes the repository. Jobs it started go on. */
  close(): void;
  [Symbol.dispose](): void;
}

/** A running long operation. */
export class Job<Result> {
  private constructor();

  progress(): Progress;
  /** Asks the job to stop; `wait` then throws CancelledError. */
  cancel(): void;
  /**
   * The result; it can be asked for again. When `timeout` milliseconds pass
   * first, throws a DOMException named TimeoutError, and the job goes on. When
   * `signal` is aborted first, cancels the job and throws its reason.
   */
  wait(options?: { timeout?: number; signal?: AbortSignal }): Promise<Result>;
  /**
   * The progress, about every `interval` milliseconds (200 by default) until
   * the job ends; throws its error if it fails. `wait` then gives the result.
   */
  watch(options?: {
    interval?: number;
    signal?: AbortSignal;
  }): AsyncGenerator<Progress, void, undefined>;

  /** Releases the job; one that still runs is cancelled and waited for. */
  close(): void;
  [Symbol.dispose](): void;
}

/**
 * A file of a snapshot. Iterating it gives its content in pieces, so
 * `Readable.from(reader)` makes a stream of it.
 */
export class FileReader implements Iterable<Buffer> {
  private constructor();

  /** Fills `buffer` as far as it can and gives how many bytes; 0 is the end of the file. */
  read(buffer: Uint8Array): number;
  [Symbol.iterator](): Generator<Buffer, void, undefined>;

  close(): void;
  [Symbol.dispose](): void;
}

/**
 * A file being added to a backup. Only `finish` stores it; closing it before
 * stores nothing. Other writes to the repository wait until it is finished or
 * closed, so do not start one in between.
 */
export class FileWriter {
  private constructor();

  write(data: string | Uint8Array): void;
  finish(): AddFileOutcome;

  close(): void;
  [Symbol.dispose](): void;
}
