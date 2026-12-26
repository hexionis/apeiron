> **English:** [README.md](README.md)

# C# için Apeiron

.NET 10 ve sonrası için, Apeiron'un C ABI'si üzerinde bağımlılığı olmayan ince bir katman ([docs/SDK.tr.md](../../docs/SDK.tr.md)). Her işlemin tipli değerleri olan bir yöntemi vardır, uzun olanlar bir `Job` verir; `catch (ApeironException e) when (e.Kind == ErrorKind.NotFound)` tek bir hata türünü yakalar.

NuGet'te değildir. Kütüphaneyi `cargo build --release -p apeiron-ffi-rs` ile derleyin ve projeyi bir programa `dotnet add reference /path/to/apeiron/sdk/csharp/Apeiron` ile ekleyin. `APEIRON_LIB`'i `target/release/libapeiron.so` dosyasına (macOS'ta `libapeiron.dylib`, Windows'ta `apeiron.dll`) yöneltin ya da dosyayı programın yanına kopyalayın.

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

[Example/Program.cs](Example/Program.cs) bütün bir programdır. Testler: `APEIRON_LIB=… dotnet test sdk/csharp/Tests`. `Types.cs` içindeki türleri `sdk/generate.py` yazar.
