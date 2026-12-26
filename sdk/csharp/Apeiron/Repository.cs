using System.Text.Json;

namespace Apeiron;

/// <summary>
/// An open repository. Every operation has a method of its name; those that
/// need no repository are static. It can be used from several threads at once.
/// </summary>
public sealed partial class Repository : IDisposable
{
    private static readonly RepoHandle None = new();

    private readonly RepoHandle handle;

    private Repository(RepoHandle handle) => this.handle = handle;

    /// <summary>Creates a repository in a new or empty folder and opens it.</summary>
    public static Repository Init(string path)
    {
        Native.CheckAbi();
        Native.Check(Native.RepoInit(path, out var handle));
        return new(handle);
    }

    /// <summary>Creates an encrypted repository; also gives its recovery key,
    /// to be shown to the user once.</summary>
    public static Repository InitEncrypted(string path, string password, out string recoveryKey)
    {
        Native.CheckAbi();
        Native.Check(Native.RepoInitEncrypted(path, password, out var handle, out var key));
        recoveryKey = Native.Take(key);
        return new(handle);
    }

    /// <summary>Opens a repository; an encrypted one needs its password or
    /// recovery key.</summary>
    public static Repository Open(string path, string? password = null)
    {
        Native.CheckAbi();
        RepoHandle handle;
        Native.Check(
            password is null
                ? Native.RepoOpen(path, out handle)
                : Native.RepoUnlock(path, password, out handle)
        );
        return new(handle);
    }

    /// <summary>Runs a short operation by its name, with any request that can
    /// be written as JSON.</summary>
    public JsonElement Call(string operation, object? request = null) =>
        CallOn<JsonElement>(this, operation, request);

    /// <summary>Starts a long operation by its name.</summary>
    public Job<JsonElement> Start(string operation, object? request = null) =>
        StartOn<JsonElement>(this, operation, request);

    /// <summary>Opens a file of a snapshot for reading (docs/SDK.md §2.3).</summary>
    public FileReader OpenFile(ListRequest request)
    {
        Native.Check(Native.ReaderOpen(handle, Native.Request(request), out var reader));
        return new(reader);
    }

    /// <summary>Starts adding a file to a backup, as a new snapshot of its ref.</summary>
    public FileWriter AddFile(AddFileOptions request)
    {
        Native.Check(Native.WriterOpen(handle, Native.Request(request), out var writer));
        return new(writer);
    }

    /// <summary>Closes the repository, after the calls that use it have ended.
    /// Jobs it started go on.</summary>
    public void Dispose() => handle.Dispose();

    private static T CallOn<T>(Repository? repo, string operation, object? request)
    {
        Native.CheckAbi();
        Native.Check(Native.Call(repo?.handle ?? None, operation, Native.Request(request), out var result));
        return Native.Result<T>(result);
    }

    private static Job<T> StartOn<T>(Repository? repo, string operation, object? request)
    {
        Native.CheckAbi();
        Native.Check(Native.Start(repo?.handle ?? None, operation, Native.Request(request), out var job));
        return new(job);
    }
}
