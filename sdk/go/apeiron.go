// Package apeiron is the Go SDK of Apeiron: a thin layer over its C ABI
// (docs/SDK.md).
//
// Short operations give their result; long ones start a [Job]. Every
// operation has a method of its name, and those that need no repository are
// functions. A repository, job, reader or writer must be closed.
package apeiron

/*
#cgo CFLAGS: -I${SRCDIR}/../../crates/apeiron-ffi/include
#cgo LDFLAGS: -lapeiron
#include <stdlib.h>
#include "apeiron.h"
*/
import "C"

import (
	"context"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"runtime"
	"sync"
	"time"
	"unicode/utf8"
	"unsafe"
)

// The ABI version this SDK is written for (SDK.md §2).
const (
	abiMajor = 0
	abiMinor = 2
)

// Error is an error of Apeiron. To ask for a kind of error, use errors.Is
// with one of the kinds: errors.Is(err, apeiron.ErrNotFound).
type Error struct {
	// The stable number of the error (docs/API.md §8.6).
	Code    int       `json:"code"`
	Kind    ErrorKind `json:"kind"`
	Message string    `json:"message"`
	// The path it is about; empty if none.
	Path string `json:"path"`
}

func (e *Error) Error() string { return e.Message }

// Is reports whether target is the kind of this error.
func (e *Error) Is(target error) bool { return target == error(e.Kind) }

// Error makes a kind of error something to compare an error with.
func (k ErrorKind) Error() string { return string(k) }

// Name is a path or name as its bytes, which need not be UTF-8.
type Name string

// MarshalJSON writes text, or the bytes in hexadecimal if they are not UTF-8.
func (n Name) MarshalJSON() ([]byte, error) {
	if utf8.ValidString(string(n)) {
		return json.Marshal(string(n))
	}
	return json.Marshal(map[string]string{"hex": hex.EncodeToString([]byte(n))})
}

// UnmarshalJSON reads what MarshalJSON writes.
func (n *Name) UnmarshalJSON(data []byte) error {
	var text string
	if json.Unmarshal(data, &text) == nil {
		*n = Name(text)
		return nil
	}
	var raw struct{ Hex string }
	if err := json.Unmarshal(data, &raw); err != nil {
		return err
	}
	b, err := hex.DecodeString(raw.Hex)
	*n = Name(b)
	return err
}

func closed(what string) error {
	return &Error{Code: 4, Kind: ErrInvalidInput, Message: "the " + what + " is closed"}
}

// checkABI refuses a library this SDK was not written for.
var checkABI = sync.OnceValue(func() error {
	v := uint32(C.apeiron_abi_version())
	if major, minor := v>>16, v&0xffff; major != abiMajor || minor < abiMinor {
		return &Error{Code: 10, Kind: ErrUnsupported, Message: fmt.Sprintf(
			"this SDK needs ABI %d.%d or a later %d.x; the library has %d.%d",
			abiMajor, abiMinor, abiMajor, major, minor)}
	}
	return nil
})

// checked runs a function of the library and gives its error. The library
// keeps the error of each thread, so both are asked for on the same one.
func checked(f func() C.int32_t) error {
	runtime.LockOSThread()
	defer runtime.UnlockOSThread()
	code := f()
	if code == 0 {
		return nil
	}
	e := &Error{Code: int(code), Kind: ErrInternal, Message: "unknown error"}
	if last := C.apeiron_last_error(); last != nil {
		if err := json.Unmarshal([]byte(C.GoString(last)), e); err != nil {
			return err
		}
	}
	return e
}

// take reads and frees a string of the library.
func take(s *C.char) []byte {
	defer C.apeiron_string_free(s)
	return []byte(C.GoString(s))
}

// asked is a request as the library takes it, to be freed.
func asked(request any) (*C.char, error) {
	data, err := json.Marshal(request)
	if err != nil {
		return nil, err
	}
	return C.CString(string(data)), nil
}

func free(s *C.char) { C.free(unsafe.Pointer(s)) }

// Repository is an open repository. It can be used from several goroutines
// at once.
type Repository struct {
	// Held for reading by every call, so that Close waits for them.
	mu  sync.RWMutex
	raw *C.apeiron_repo
}

func opened(open func(out **C.apeiron_repo) C.int32_t) (*Repository, error) {
	if err := checkABI(); err != nil {
		return nil, err
	}
	var raw *C.apeiron_repo
	if err := checked(func() C.int32_t { return open(&raw) }); err != nil {
		return nil, err
	}
	return &Repository{raw: raw}, nil
}

// Init creates a repository in a new or empty folder and opens it.
func Init(path string) (*Repository, error) {
	p := C.CString(path)
	defer free(p)
	return opened(func(out **C.apeiron_repo) C.int32_t { return C.apeiron_repo_init(p, out) })
}

// InitEncrypted creates an encrypted repository; it also gives its recovery
// key, to be shown to the user once.
func InitEncrypted(path, password string) (*Repository, string, error) {
	p, w := C.CString(path), C.CString(password)
	defer free(p)
	defer free(w)
	var key *C.char
	repo, err := opened(func(out **C.apeiron_repo) C.int32_t {
		return C.apeiron_repo_init_encrypted(p, w, out, &key)
	})
	if err != nil {
		return nil, "", err
	}
	return repo, string(take(key)), nil
}

// Open opens a repository that is not encrypted.
func Open(path string) (*Repository, error) {
	p := C.CString(path)
	defer free(p)
	return opened(func(out **C.apeiron_repo) C.int32_t { return C.apeiron_repo_open(p, out) })
}

// Unlock opens a repository with a password or its recovery key.
func Unlock(path, secret string) (*Repository, error) {
	p, s := C.CString(path), C.CString(secret)
	defer free(p)
	defer free(s)
	return opened(func(out **C.apeiron_repo) C.int32_t { return C.apeiron_repo_unlock(p, s, out) })
}

// Close closes the repository, after the calls that use it have ended. Jobs
// it started go on.
func (r *Repository) Close() error {
	r.mu.Lock()
	defer r.mu.Unlock()
	C.apeiron_repo_free(r.raw)
	r.raw = nil
	return nil
}

// with runs f with the handle of the repository, or none for a nil one.
func (r *Repository) with(f func(*C.apeiron_repo) C.int32_t) error {
	if r == nil {
		if err := checkABI(); err != nil {
			return err
		}
		return checked(func() C.int32_t { return f(nil) })
	}
	r.mu.RLock()
	defer r.mu.RUnlock()
	if r.raw == nil {
		return closed("repository")
	}
	return checked(func() C.int32_t { return f(r.raw) })
}

func call[T any](r *Repository, operation string, request any) (T, error) {
	var result T
	q, err := asked(request)
	if err != nil {
		return result, err
	}
	defer free(q)
	op := C.CString(operation)
	defer free(op)
	var out *C.char
	err = r.with(func(raw *C.apeiron_repo) C.int32_t { return C.apeiron_call(raw, op, q, &out) })
	if err != nil {
		return result, err
	}
	err = json.Unmarshal(take(out), &result)
	return result, err
}

func start[T any](r *Repository, operation string, request any) (*Job[T], error) {
	q, err := asked(request)
	if err != nil {
		return nil, err
	}
	defer free(q)
	op := C.CString(operation)
	defer free(op)
	var raw *C.apeiron_job
	err = r.with(func(repo *C.apeiron_repo) C.int32_t { return C.apeiron_start(repo, op, q, &raw) })
	if err != nil {
		return nil, err
	}
	return &Job[T]{raw: raw}, nil
}

// Call runs a short operation by its name, with any request that JSON can
// hold, and gives its result as JSON.
func (r *Repository) Call(operation string, request any) (json.RawMessage, error) {
	return call[json.RawMessage](r, operation, request)
}

// Start starts a long operation by its name.
func (r *Repository) Start(operation string, request any) (*Job[json.RawMessage], error) {
	return start[json.RawMessage](r, operation, request)
}

// Job is a running long operation whose result is a T.
type Job[T any] struct {
	// The library takes one call at a time.
	mu     sync.Mutex
	raw    *C.apeiron_job
	done   bool
	result T
	err    error
}

// step is how long one call waits, and so how long another may have to.
const step = 50 * time.Millisecond

func (j *Job[T]) with(f func() C.int32_t) error {
	j.mu.Lock()
	defer j.mu.Unlock()
	if j.raw == nil {
		return closed("job")
	}
	return checked(f)
}

// Progress is how far the job is.
func (j *Job[T]) Progress() (Progress, error) {
	var progress Progress
	var out *C.char
	err := j.with(func() C.int32_t { return C.apeiron_job_progress(j.raw, &out) })
	if err != nil {
		return progress, err
	}
	err = json.Unmarshal(take(out), &progress)
	return progress, err
}

// Cancel asks the job to stop; Wait then gives ErrCancelled.
func (j *Job[T]) Cancel() error {
	return j.with(func() C.int32_t { return C.apeiron_job_cancel(j.raw) })
}

// poll waits at most one step for the end of the job. The library gives the
// result or the error once, so it is kept.
func (j *Job[T]) poll() bool {
	j.mu.Lock()
	defer j.mu.Unlock()
	if j.done {
		return true
	}
	if j.raw == nil {
		j.done, j.err = true, closed("job")
		return true
	}
	var out *C.char
	pending := false
	err := checked(func() C.int32_t {
		code := C.apeiron_job_wait(j.raw, C.int64_t(step.Milliseconds()), &out)
		if pending = code == C.APEIRON_PENDING; pending {
			return 0
		}
		return code
	})
	if pending {
		return false
	}
	if err == nil {
		err = json.Unmarshal(take(out), &j.result)
	}
	j.done, j.err = true, err
	return true
}

// Wait waits for the job and gives its result; it can be called again. If ctx
// ends first, the job is cancelled, and the error is that of ctx.
func (j *Job[T]) Wait(ctx context.Context) (T, error) {
	return j.Watch(ctx, 0, nil)
}

// Watch is Wait that calls onProgress about every interval meanwhile.
func (j *Job[T]) Watch(ctx context.Context, interval time.Duration, onProgress func(Progress)) (T, error) {
	var none T
	var shown time.Time
	for {
		if ctx.Err() != nil {
			if err := j.Cancel(); err != nil {
				return none, err
			}
			return none, ctx.Err()
		}
		if onProgress != nil && time.Since(shown) >= interval {
			progress, err := j.Progress()
			if err != nil {
				return none, err
			}
			onProgress(progress)
			shown = time.Now()
		}
		if j.poll() {
			return j.result, j.err
		}
	}
}

// Close releases the job; one that still runs is cancelled and waited for.
func (j *Job[T]) Close() error {
	j.mu.Lock()
	defer j.mu.Unlock()
	C.apeiron_job_free(j.raw)
	j.raw = nil
	return nil
}

// FileReader is a file of a snapshot, read piece by piece (docs/SDK.md §2.3).
// Use it from one goroutine at a time.
type FileReader struct{ raw *C.apeiron_reader }

var _ io.ReadCloser = (*FileReader)(nil)

// OpenFile opens a file of a snapshot for reading.
func (r *Repository) OpenFile(request ListRequest) (*FileReader, error) {
	q, err := asked(request)
	if err != nil {
		return nil, err
	}
	defer free(q)
	var raw *C.apeiron_reader
	err = r.with(func(repo *C.apeiron_repo) C.int32_t { return C.apeiron_reader_open(repo, q, &raw) })
	if err != nil {
		return nil, err
	}
	return &FileReader{raw}, nil
}

// Read reads the next bytes. After an error, every later read fails too.
func (f *FileReader) Read(p []byte) (int, error) {
	if f.raw == nil {
		return 0, closed("file")
	}
	if len(p) == 0 {
		return 0, nil
	}
	var n C.uintptr_t
	err := checked(func() C.int32_t {
		return C.apeiron_reader_read(f.raw, (*C.uint8_t)(&p[0]), C.uintptr_t(len(p)), &n)
	})
	if err != nil {
		return 0, err
	}
	if n == 0 {
		return 0, io.EOF
	}
	return int(n), nil
}

// Close releases the reader.
func (f *FileReader) Close() error {
	C.apeiron_reader_free(f.raw)
	f.raw = nil
	return nil
}

// FileWriter is a file being added to a backup (docs/SDK.md §2.3). Only
// Finish stores it; closing it before stores nothing. Other writes to the
// repository wait until it is finished or closed, so the goroutine that has
// it must not start one in between.
type FileWriter struct{ raw *C.apeiron_writer }

var _ io.WriteCloser = (*FileWriter)(nil)

// AddFile starts adding a file to a backup, as a new snapshot of its ref.
func (r *Repository) AddFile(request AddFileOptions) (*FileWriter, error) {
	q, err := asked(request)
	if err != nil {
		return nil, err
	}
	defer free(q)
	var raw *C.apeiron_writer
	err = r.with(func(repo *C.apeiron_repo) C.int32_t { return C.apeiron_writer_open(repo, q, &raw) })
	if err != nil {
		return nil, err
	}
	return &FileWriter{raw}, nil
}

// Write adds bytes to the file.
func (f *FileWriter) Write(p []byte) (int, error) {
	if f.raw == nil {
		return 0, closed("file")
	}
	if len(p) == 0 {
		return 0, nil
	}
	err := checked(func() C.int32_t {
		return C.apeiron_writer_write(f.raw, (*C.uint8_t)(&p[0]), C.uintptr_t(len(p)))
	})
	if err != nil {
		return 0, err
	}
	return len(p), nil
}

// Finish ends the file and stores it.
func (f *FileWriter) Finish() (AddFileOutcome, error) {
	var outcome AddFileOutcome
	if f.raw == nil {
		return outcome, closed("file")
	}
	var out *C.char
	if err := checked(func() C.int32_t { return C.apeiron_writer_finish(f.raw, &out) }); err != nil {
		return outcome, err
	}
	err := json.Unmarshal(take(out), &outcome)
	return outcome, err
}

// Close releases the writer. If it was not finished, nothing is stored.
func (f *FileWriter) Close() error {
	C.apeiron_writer_free(f.raw)
	f.raw = nil
	return nil
}
