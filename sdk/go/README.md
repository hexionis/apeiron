> **Türkçe:** [README.tr.md](README.tr.md)

# Apeiron for Go

A thin layer over the C ABI of Apeiron ([docs/SDK.md](../../docs/SDK.md)) with cgo, so it needs a C compiler. Every operation has a typed method, long ones give a `Job`, and `errors.Is(err, apeiron.ErrNotFound)` asks for the kind of an error.

It is used from a clone of this repository, because it reads the C header there. In the `go.mod` of a program:

```
require github.com/efe-clk/apeiron/sdk/go v0.0.0
replace github.com/efe-clk/apeiron/sdk/go => /path/to/apeiron/sdk/go
```

Build the library with `cargo build --release -p apeiron-ffi-rs`, then say where it is when building and running:

```bash
CGO_LDFLAGS="-L/path/to/apeiron/target/release" LD_LIBRARY_PATH=/path/to/apeiron/target/release go run .
```

On macOS the second variable is `DYLD_LIBRARY_PATH`. On Windows, copy `apeiron.dll` alone into a folder and give that folder to `-L` and `PATH`: beside it, the linker would take the static library, which is for another compiler.

[example/main.go](example/main.go) is a whole program. Tests: `go test ./...` in this folder, with the same variables. The types in `types.go` are written by `sdk/generate.py`.
