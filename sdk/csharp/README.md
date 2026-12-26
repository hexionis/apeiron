> **Türkçe:** [README.tr.md](README.tr.md)

# Apeiron for C#

A thin layer over the C ABI of Apeiron ([docs/SDK.md](../../docs/SDK.md)) for .NET 10 and later, with no dependency. Every operation has a method with typed values, long ones give a `Job`, and `catch (ApeironException e) when (e.Kind == ErrorKind.NotFound)` catches one kind of error.

It is not on NuGet. Build the library with `cargo build --release -p apeiron-ffi-rs` and add the project to a program with `dotnet add reference /path/to/apeiron/sdk/csharp/Apeiron`. Point `APEIRON_LIB` at `target/release/libapeiron.so` (`libapeiron.dylib` on macOS, `apeiron.dll` on Windows), or copy the file next to the program.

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

[Example/Program.cs](Example/Program.cs) is a whole program. Tests: `APEIRON_LIB=… dotnet test sdk/csharp/Tests`. The types in `Types.cs` are written by `sdk/generate.py`.
