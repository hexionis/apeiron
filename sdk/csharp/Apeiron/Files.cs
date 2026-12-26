namespace Apeiron;

/// <summary>What the two streams of files share: they only go forward.</summary>
public abstract class FileContent : Stream
{
    private protected FileContent() { }

    public override bool CanRead => false;

    public override bool CanWrite => false;

    public override bool CanSeek => false;

    public override long Length => throw new NotSupportedException();

    public override long Position
    {
        get => throw new NotSupportedException();
        set => throw new NotSupportedException();
    }

    public override void Flush() { }

    public override long Seek(long offset, SeekOrigin origin) => throw new NotSupportedException();

    public override void SetLength(long value) => throw new NotSupportedException();

    public override int Read(byte[] buffer, int offset, int count)
    {
        ValidateBufferArguments(buffer, offset, count);
        return Read(buffer.AsSpan(offset, count));
    }

    public override int Read(Span<byte> buffer) => throw new NotSupportedException();

    public override void Write(byte[] buffer, int offset, int count)
    {
        ValidateBufferArguments(buffer, offset, count);
        Write(buffer.AsSpan(offset, count));
    }

    public override void Write(ReadOnlySpan<byte> buffer) => throw new NotSupportedException();
}

/// <summary>A file of a snapshot (docs/SDK.md §2.3). After an error, every
/// later read fails too. Use it from one thread at a time.</summary>
public sealed class FileReader : FileContent
{
    private readonly ReaderHandle handle;

    internal FileReader(ReaderHandle handle) => this.handle = handle;

    public override bool CanRead => !handle.IsClosed;

    public override int Read(Span<byte> buffer)
    {
        if (buffer.IsEmpty)
        {
            return 0;
        }
        Native.Check(Native.ReaderRead(handle, buffer, (nuint)buffer.Length, out var read));
        return (int)read;
    }

    protected override void Dispose(bool disposing)
    {
        handle.Dispose();
        base.Dispose(disposing);
    }
}

/// <summary>A file being added to a backup (docs/SDK.md §2.3). Only
/// <see cref="Finish"/> stores it; closing it before stores nothing. Other
/// writes to the repository wait until it is finished or closed, so the thread
/// that has it must not start one in between.</summary>
public sealed class FileWriter : FileContent
{
    private readonly WriterHandle handle;

    internal FileWriter(WriterHandle handle) => this.handle = handle;

    public override bool CanWrite => !handle.IsClosed;

    public override void Write(ReadOnlySpan<byte> buffer)
    {
        if (!buffer.IsEmpty)
        {
            Native.Check(Native.WriterWrite(handle, buffer, (nuint)buffer.Length));
        }
    }

    /// <summary>Ends the file and stores it.</summary>
    public AddFileOutcome Finish()
    {
        Native.Check(Native.WriterFinish(handle, out var result));
        return Native.Result<AddFileOutcome>(result);
    }

    protected override void Dispose(bool disposing)
    {
        handle.Dispose();
        base.Dispose(disposing);
    }
}
