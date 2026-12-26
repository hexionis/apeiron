package apeiron

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"testing/iotest"
	"time"
)

func must[T any](t *testing.T) func(T, error) T {
	return func(value T, err error) T {
		t.Helper()
		if err != nil {
			t.Fatal(err)
		}
		return value
	}
}

// setup makes a repository and a folder with one file.
func setup(t *testing.T) (repo *Repository, source string) {
	t.Helper()
	dir := t.TempDir()
	source = filepath.Join(dir, "src")
	if err := os.MkdirAll(source, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(source, "a.txt"), []byte("hello"), 0o644); err != nil {
		t.Fatal(err)
	}
	repo = must[*Repository](t)(Init(filepath.Join(dir, "repo")))
	t.Cleanup(func() { repo.Close() })
	return repo, source
}

func backup(t *testing.T, repo *Repository, source string) BackupOutcome {
	t.Helper()
	job := must[*Job[BackupOutcome]](t)(repo.Backup(BackupOptions{Source: source, Ref: "main"}))
	defer job.Close()
	return must[BackupOutcome](t)(job.Wait(context.Background()))
}

func TestTypedOperations(t *testing.T) {
	repo, source := setup(t)
	done := backup(t, repo, source)
	if done.Files != 1 || done.Bytes != 5 {
		t.Fatalf("%+v", done)
	}
	entries := must[[]EntryInfo](t)(repo.List(ListRequest{Snapshot: "main"}))
	if len(entries) != 1 || entries[0].Name != "a.txt" || *entries[0].Size != 5 || entries[0].Kind != KindFile {
		t.Fatalf("%+v", entries)
	}
	page := must[LogPage](t)(repo.Log(LogRequest{Start: "main", Limit: new(1)}))
	if len(page.Snapshots) != 1 || page.Snapshots[0].ID != done.Snapshot {
		t.Fatalf("%+v", page)
	}
	if err := repo.DeleteRef(DeleteRefRequest{Name: "main", Expected: done.Snapshot}); err != nil {
		t.Fatal(err)
	}
	if refs := must[[]RefInfo](t)(repo.Refs()); len(refs) != 0 {
		t.Fatalf("%+v", refs)
	}
	if found := must[[]PluginInfo](t)(Plugins(PluginDirRequest{Dir: new(t.TempDir())})); len(found) != 0 {
		t.Fatalf("%+v", found)
	}
}

func TestErrorsHaveKinds(t *testing.T) {
	repo, source := setup(t)
	_, err := repo.Resolve(SpecRequest{Spec: "main"})
	if !errors.Is(err, ErrNotFound) || errors.Is(err, ErrIo) {
		t.Fatal(err)
	}
	var e *Error
	if !errors.As(err, &e) || e.Code == 0 || e.Message == "" {
		t.Fatalf("%+v", e)
	}
	job := must[*Job[BackupOutcome]](t)(repo.Backup(BackupOptions{Source: source + "-missing", Ref: "main"}))
	for range 2 {
		if _, err := job.Wait(context.Background()); !errors.Is(err, ErrNotFound) {
			t.Fatal(err)
		}
	}
	job.Close()
	if _, err := job.Progress(); !errors.Is(err, ErrInvalidInput) {
		t.Fatal(err)
	}
	repo.Close()
	repo.Close()
	if _, err := repo.Info(); !errors.Is(err, ErrInvalidInput) {
		t.Fatal(err)
	}
}

func TestJobsShowProgressAndStop(t *testing.T) {
	repo, source := setup(t)
	job := must[*Job[BackupOutcome]](t)(repo.Backup(BackupOptions{Source: source, Ref: "main"}))
	defer job.Close()
	shown := 0
	done := must[BackupOutcome](t)(job.Watch(context.Background(), time.Millisecond, func(p Progress) {
		if p.Phase == "" {
			t.Errorf("%+v", p)
		}
		shown++
	}))
	if shown == 0 || done.Files != 1 {
		t.Fatal(shown, done)
	}
	if again := must[BackupOutcome](t)(job.Wait(context.Background())); again.Snapshot != done.Snapshot {
		t.Fatal(again)
	}

	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	stopped := must[*Job[BackupOutcome]](t)(repo.Backup(BackupOptions{Source: source, Ref: "other"}))
	defer stopped.Close()
	if _, err := stopped.Wait(ctx); !errors.Is(err, context.Canceled) {
		t.Fatal(err)
	}
}

func TestFilesAsStreams(t *testing.T) {
	repo, _ := setup(t)
	content := bytes.Repeat([]byte("0123456789abcdef"), 200_000)
	add := AddFileOptions{Ref: "main", Folder: "in", Name: "big.bin"}
	file := must[*FileWriter](t)(repo.AddFile(add))
	must[int64](t)(io.Copy(file, bytes.NewReader(content)))
	outcome := must[AddFileOutcome](t)(file.Finish())
	file.Close()
	if outcome.Size != uint64(len(content)) {
		t.Fatalf("%+v", outcome)
	}
	// Closed without Finish, it stores nothing.
	add.Name = "half.bin"
	half := must[*FileWriter](t)(repo.AddFile(add))
	must[int](t)(half.Write([]byte("x")))
	half.Close()
	if _, err := half.Write([]byte("x")); !errors.Is(err, ErrInvalidInput) {
		t.Fatal(err)
	}

	reader := must[*FileReader](t)(repo.OpenFile(ListRequest{Snapshot: "main", Path: "in/big.bin"}))
	defer reader.Close()
	if err := iotest.TestReader(io.LimitReader(reader, 100), content[:100]); err != nil {
		t.Fatal(err)
	}
	rest := must[[]byte](t)(io.ReadAll(reader))
	if !bytes.Equal(rest, content[100:]) {
		t.Fatal("other bytes")
	}
	if _, err := repo.OpenFile(ListRequest{Snapshot: "main", Path: "in/half.bin"}); !errors.Is(err, ErrNotFound) {
		t.Fatal(err)
	}
}

func TestNamesThatAreNotUTF8(t *testing.T) {
	for _, name := range []Name{"plain", "ğüş", "\xff\x00"} {
		data := must[[]byte](t)(json.Marshal(name))
		var back Name
		if err := json.Unmarshal(data, &back); err != nil || back != name {
			t.Fatalf("%q %s %q %v", name, data, back, err)
		}
	}
}

// Each goroutine gets its own error, whichever thread it runs on.
func TestManyGoroutines(t *testing.T) {
	repo, source := setup(t)
	backup(t, repo, source)
	var wg sync.WaitGroup
	for i := range 32 {
		wg.Go(func() {
			for range 50 {
				if i%2 == 0 {
					if _, err := repo.Resolve(SpecRequest{Spec: "main"}); err != nil {
						t.Error(err)
					}
				} else if _, err := repo.Resolve(SpecRequest{Spec: "missing"}); !errors.Is(err, ErrNotFound) {
					t.Error(err)
				}
			}
		})
	}
	wg.Wait()
}

// The shared scenarios (docs/SDK.md §6).
func TestConformance(t *testing.T) {
	files := must[[]string](t)(filepath.Glob("../conformance/*.json"))
	if len(files) < 4 {
		t.Fatal(files)
	}
	for _, file := range files {
		t.Run(filepath.Base(file), func(t *testing.T) { conform(t, file) })
	}
}

func conform(t *testing.T, file string) {
	var scenario struct{ Steps []json.RawMessage }
	if err := json.Unmarshal(must[[]byte](t)(os.ReadFile(file)), &scenario); err != nil {
		t.Fatal(err)
	}
	tmp := t.TempDir()
	quoted := must[[]byte](t)(json.Marshal(tmp))
	var repo *Repository
	defer func() {
		if repo != nil {
			repo.Close()
		}
	}()
	for i, raw := range scenario.Steps {
		text := strings.ReplaceAll(string(raw), "$TMP", string(quoted[1:len(quoted)-1]))
		var step struct {
			Write, Remove, Read, Init, Open, Call, Start *string
			Text, Error                                  string
			Password                                     *string
			Request                                      json.RawMessage
			Expect                                       any
		}
		if err := json.Unmarshal([]byte(text), &step); err != nil {
			t.Fatal(err)
		}
		if step.Request == nil {
			step.Request = json.RawMessage("{}")
		}
		path := func(name *string) string { return filepath.Join(tmp, filepath.FromSlash(*name)) }
		var result json.RawMessage
		var next *Repository
		var err error
		switch {
		case step.Write != nil:
			if err = os.MkdirAll(filepath.Dir(path(step.Write)), 0o755); err == nil {
				err = os.WriteFile(path(step.Write), []byte(step.Text), 0o644)
			}
		case step.Remove != nil:
			err = os.Remove(path(step.Remove))
		case step.Read != nil:
			if read := must[[]byte](t)(os.ReadFile(path(step.Read))); string(read) != step.Text {
				t.Fatalf("step %d: %s\ngot %s", i+1, text, read)
			}
		case step.Init != nil && step.Password != nil:
			var key string
			if next, key, err = InitEncrypted(path(step.Init), *step.Password); err == nil && key == "" {
				t.Fatal("no recovery key")
			}
		case step.Init != nil:
			next, err = Init(path(step.Init))
		case step.Open != nil && step.Password != nil:
			next, err = Unlock(path(step.Open), *step.Password)
		case step.Open != nil:
			next, err = Open(path(step.Open))
		case step.Call != nil:
			result, err = repo.Call(*step.Call, step.Request)
		case step.Start != nil:
			var job *Job[json.RawMessage]
			if job, err = repo.Start(*step.Start, step.Request); err == nil {
				result, err = job.Wait(context.Background())
				job.Close()
			}
		default:
			t.Fatalf("step %d: unknown: %s", i+1, text)
		}
		if next != nil {
			if repo != nil {
				repo.Close()
			}
			repo = next
		}
		if step.Error != "" {
			if !errors.Is(err, ErrorKind(step.Error)) {
				t.Fatalf("step %d: %s\ngot %v %s", i+1, text, err, result)
			}
			continue
		}
		if err != nil {
			t.Fatalf("step %d: %s\n%v", i+1, text, err)
		}
		if step.Expect != nil {
			var got any
			if err := json.Unmarshal(result, &got); err != nil {
				t.Fatal(err)
			}
			if !holds(got, step.Expect) {
				t.Fatalf("step %d: %s\ngot %s", i+1, text, result)
			}
		}
	}
}

// holds reports whether got has everything in want: objects by key, lists
// element by element with the same length, other values by equality.
func holds(got, want any) bool {
	switch want := want.(type) {
	case map[string]any:
		got, ok := got.(map[string]any)
		for k, v := range want {
			g, there := got[k]
			ok = ok && there && holds(g, v)
		}
		return ok
	case []any:
		got, ok := got.([]any)
		ok = ok && len(got) == len(want)
		for i := 0; ok && i < len(want); i++ {
			ok = holds(got[i], want[i])
		}
		return ok
	}
	return got == want
}
