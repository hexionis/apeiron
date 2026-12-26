using System.Runtime.InteropServices;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace Apeiron;

/// <summary>The C ABI (docs/SDK.md §2) and the values that cross it.</summary>
internal static partial class Native
{
    private const string Library = "apeiron";

    // The ABI version this SDK is written for.
    private const uint AbiMajor = 0;
    private const uint AbiMinor = 2;

    internal const int Pending = -1;

    private static readonly JsonSerializerOptions Json = new()
    {
        DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull,
    };

    private static bool checkedAbi;

    static Native() =>
        NativeLibrary.SetDllImportResolver(
            typeof(Native).Assembly,
            (name, _, _) =>
                name == Library && Environment.GetEnvironmentVariable("APEIRON_LIB") is { Length: > 0 } path
                    ? NativeLibrary.Load(Path.GetFullPath(path))
                    : 0
        );

    /// <summary>Refuses a library this SDK was not written for.</summary>
    internal static void CheckAbi()
    {
        if (checkedAbi)
        {
            return;
        }
        var version = AbiVersion();
        var (major, minor) = (version >> 16, version & 0xffff);
        if (major != AbiMajor || minor < AbiMinor)
        {
            throw new ApeironException(
                10,
                ErrorKind.Unsupported,
                $"this SDK needs ABI {AbiMajor}.{AbiMinor} or a later {AbiMajor}.x; the library has {major}.{minor}"
            );
        }
        checkedAbi = true;
    }

    /// <summary>Throws the error of a call that failed. The library keeps the
    /// error of each thread, so this comes right after the call.</summary>
    internal static void Check(int code)
    {
        if (code == 0)
        {
            return;
        }
        var last = Marshal.PtrToStringUTF8(LastError());
        var error = last is null ? null : JsonSerializer.Deserialize<ErrorInfo>(last);
        throw new ApeironException(
            code,
            error?.Kind ?? ErrorKind.Internal,
            error?.Message ?? "unknown error",
            error?.Path
        );
    }

    internal static string Request(object? request) =>
        request is null ? "{}" : JsonSerializer.Serialize(request, request.GetType(), Json);

    /// <summary>Reads and frees a string of the library.</summary>
    internal static string Take(nint text)
    {
        try
        {
            return Marshal.PtrToStringUTF8(text)!;
        }
        finally
        {
            StringFree(text);
        }
    }

    internal static T Result<T>(nint text) => JsonSerializer.Deserialize<T>(Take(text), Json)!;

    [LibraryImport(Library, EntryPoint = "apeiron_abi_version")]
    private static partial uint AbiVersion();

    [LibraryImport(Library, EntryPoint = "apeiron_last_error")]
    private static partial nint LastError();

    [LibraryImport(Library, EntryPoint = "apeiron_string_free")]
    private static partial void StringFree(nint text);

    [LibraryImport(Library, EntryPoint = "apeiron_repo_init", StringMarshalling = StringMarshalling.Utf8)]
    internal static partial int RepoInit(string path, out RepoHandle repo);

    [LibraryImport(Library, EntryPoint = "apeiron_repo_init_encrypted", StringMarshalling = StringMarshalling.Utf8)]
    internal static partial int RepoInitEncrypted(string path, string password, out RepoHandle repo, out nint key);

    [LibraryImport(Library, EntryPoint = "apeiron_repo_open", StringMarshalling = StringMarshalling.Utf8)]
    internal static partial int RepoOpen(string path, out RepoHandle repo);

    [LibraryImport(Library, EntryPoint = "apeiron_repo_unlock", StringMarshalling = StringMarshalling.Utf8)]
    internal static partial int RepoUnlock(string path, string secret, out RepoHandle repo);

    [LibraryImport(Library, EntryPoint = "apeiron_repo_free")]
    internal static partial void RepoFree(nint repo);

    [LibraryImport(Library, EntryPoint = "apeiron_call", StringMarshalling = StringMarshalling.Utf8)]
    internal static partial int Call(RepoHandle repo, string operation, string request, out nint result);

    [LibraryImport(Library, EntryPoint = "apeiron_start", StringMarshalling = StringMarshalling.Utf8)]
    internal static partial int Start(RepoHandle repo, string operation, string request, out JobHandle job);

    [LibraryImport(Library, EntryPoint = "apeiron_job_progress")]
    internal static partial int JobProgress(JobHandle job, out nint progress);

    [LibraryImport(Library, EntryPoint = "apeiron_job_cancel")]
    internal static partial int JobCancel(JobHandle job);

    [LibraryImport(Library, EntryPoint = "apeiron_job_wait")]
    internal static partial int JobWait(JobHandle job, long timeoutMs, out nint result);

    [LibraryImport(Library, EntryPoint = "apeiron_job_free")]
    internal static partial void JobFree(nint job);

    [LibraryImport(Library, EntryPoint = "apeiron_reader_open", StringMarshalling = StringMarshalling.Utf8)]
    internal static partial int ReaderOpen(RepoHandle repo, string request, out ReaderHandle reader);

    [LibraryImport(Library, EntryPoint = "apeiron_reader_read")]
    internal static partial int ReaderRead(ReaderHandle reader, Span<byte> buffer, nuint capacity, out nuint read);

    [LibraryImport(Library, EntryPoint = "apeiron_reader_free")]
    internal static partial void ReaderFree(nint reader);

    [LibraryImport(Library, EntryPoint = "apeiron_writer_open", StringMarshalling = StringMarshalling.Utf8)]
    internal static partial int WriterOpen(RepoHandle repo, string request, out WriterHandle writer);

    [LibraryImport(Library, EntryPoint = "apeiron_writer_write")]
    internal static partial int WriterWrite(WriterHandle writer, ReadOnlySpan<byte> data, nuint length);

    [LibraryImport(Library, EntryPoint = "apeiron_writer_finish")]
    internal static partial int WriterFinish(WriterHandle writer, out nint result);

    [LibraryImport(Library, EntryPoint = "apeiron_writer_free")]
    internal static partial void WriterFree(nint writer);
}

/// <summary>Something of the library that is freed once, after the calls that use it.</summary>
internal abstract class ApeironHandle() : SafeHandle(0, true)
{
    public override bool IsInvalid => handle == 0;
}

internal sealed class RepoHandle : ApeironHandle
{
    protected override bool ReleaseHandle()
    {
        Native.RepoFree(handle);
        return true;
    }
}

internal sealed class JobHandle : ApeironHandle
{
    protected override bool ReleaseHandle()
    {
        Native.JobFree(handle);
        return true;
    }
}

internal sealed class ReaderHandle : ApeironHandle
{
    protected override bool ReleaseHandle()
    {
        Native.ReaderFree(handle);
        return true;
    }
}

internal sealed class WriterHandle : ApeironHandle
{
    protected override bool ReleaseHandle()
    {
        Native.WriterFree(handle);
        return true;
    }
}
