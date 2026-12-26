using System.Text;
using Apeiron;
using Xunit;

namespace Tests;

/// <summary>A repository and a folder with one file, gone after the test.</summary>
public sealed class SdkTests : IDisposable
{
    private readonly DirectoryInfo dir = Directory.CreateTempSubdirectory("apeiron-");
    private readonly string source;
    private readonly Repository repo;

    public SdkTests()
    {
        source = Path.Combine(dir.FullName, "src");
        Directory.CreateDirectory(source);
        File.WriteAllText(Path.Combine(source, "a.txt"), "hello");
        repo = Repository.Init(Path.Combine(dir.FullName, "repo"));
    }

    public void Dispose()
    {
        repo.Dispose();
        dir.Delete(true);
    }

    private static ApeironException Fails(ErrorKind kind, Action action)
    {
        var e = Assert.Throws<ApeironException>(action);
        Assert.Equal(kind, e.Kind);
        Assert.True(e.Code > 0);
        Assert.NotEmpty(e.Message);
        return e;
    }

    [Fact]
    public void OperationsGiveTheirResults()
    {
        using var job = repo.Backup(new() { Source = source, Ref = "main" });
        var done = job.Wait();
        Assert.Equal(1, done.Files);
        Assert.Same(done, job.Wait());
        var entry = Assert.Single(repo.List(new() { Snapshot = "main" }));
        Assert.Equal("a.txt", entry.Name);
        Assert.Equal(5, entry.Size);
        Assert.Equal(Kind.File, entry.Kind);
        Assert.Empty(entry.Tags);
        Assert.Equal(done.Snapshot, repo.Log(new() { Start = "main", Limit = 1 }).Snapshots[0].Id);
        Assert.Null(repo.Preview(new() { Snapshot = "main", Path = "a.txt" }));
        repo.DeleteRef(new() { Name = "main", Expected = done.Snapshot });
        Assert.Empty(repo.Refs());
        Assert.Empty(Repository.Plugins(new() { Dir = dir.FullName }));
    }

    [Fact]
    public void ErrorsHaveKinds()
    {
        Fails(ErrorKind.NotFound, () => repo.Resolve(new() { Spec = "main" }));
        using var job = repo.Backup(new() { Source = source + "-missing", Ref = "main" });
        Fails(ErrorKind.NotFound, () => job.Wait());
        Fails(ErrorKind.NotFound, () => job.Wait());
        job.Dispose();
        Assert.Throws<ObjectDisposedException>(() => job.Progress());
        repo.Dispose();
        Assert.Throws<ObjectDisposedException>(() => repo.Info());
    }

    private sealed class Shown : IProgress<Progress>
    {
        public readonly List<Progress> All = [];

        public void Report(Progress value) => All.Add(value);
    }

    [Fact]
    public async Task JobsShowProgressAndStop()
    {
        using var job = repo.Backup(new() { Source = source, Ref = "main" });
        var shown = new Shown();
        Assert.Equal(1, (await job.WaitAsync(shown, TimeSpan.FromMilliseconds(1))).Files);
        Assert.NotEmpty(shown.All);
        Assert.DoesNotContain(shown.All, p => p.Phase == Phase.Unknown);

        // The writer holds the repository, so the backup cannot end before it.
        using var writer = repo.AddFile(new() { Ref = "other", Name = "x" });
        using var held = repo.Backup(new() { Source = source, Ref = "main", Reread = true });
        Assert.Throws<TimeoutException>(() => held.Wait(TimeSpan.FromMilliseconds(30)));
        using var stop = new CancellationTokenSource(30);
        await Assert.ThrowsAnyAsync<OperationCanceledException>(
            () => held.WaitAsync(cancellationToken: stop.Token)
        );
        writer.Dispose();
        Fails(ErrorKind.Cancelled, () => held.Wait());
    }

    [Fact]
    public async Task FilesAreStreams()
    {
        var content = Encoding.UTF8.GetBytes(string.Concat(Enumerable.Repeat("0123456789abcdef", 200_000)));
        using (var writer = repo.AddFile(new() { Ref = "main", Folder = "in", Name = "big.bin" }))
        {
            await new MemoryStream(content).CopyToAsync(writer);
            Assert.Equal(content.Length, writer.Finish().Size);
        }
        // Closed without Finish, it stores nothing.
        using (var half = repo.AddFile(new() { Ref = "main", Folder = "in", Name = "half.bin" }))
        {
            half.Write("x"u8);
        }
        using var reader = repo.OpenFile(new() { Snapshot = "main", Path = "in/big.bin" });
        var read = new MemoryStream();
        await reader.CopyToAsync(read);
        Assert.Equal(content, read.ToArray());
        Fails(ErrorKind.NotFound, () => repo.OpenFile(new() { Snapshot = "main", Path = "in/half.bin" }));
    }

    [Fact]
    public void NamesNeedNotBeText()
    {
        foreach (var name in new Name[] { "plain", "ğüş", new(new byte[] { 0xff, 0 }) })
        {
            var json = System.Text.Json.JsonSerializer.Serialize(name);
            Assert.Equal(name, System.Text.Json.JsonSerializer.Deserialize<Name>(json));
        }
    }

    // Each thread gets its own error.
    [Fact]
    public void ManyThreads()
    {
        repo.Backup(new() { Source = source, Ref = "main" }).Wait();
        Parallel.For(
            0,
            1000,
            i =>
            {
                if (i % 2 == 0)
                {
                    repo.Resolve(new() { Spec = "main" });
                }
                else
                {
                    Fails(ErrorKind.NotFound, () => repo.Resolve(new() { Spec = "missing" }));
                }
            }
        );
    }
}
