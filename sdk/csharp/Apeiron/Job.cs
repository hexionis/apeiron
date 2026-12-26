using System.Diagnostics;

namespace Apeiron;

/// <summary>A running long operation whose result is a <typeparamref name="T"/>.</summary>
public sealed class Job<T> : IDisposable
{
    private readonly JobHandle handle;

    // The library takes one call at a time.
    private readonly Lock gate = new();
    private bool done;
    private T result = default!;
    private ApeironException? error;

    internal Job(JobHandle handle) => this.handle = handle;

    /// <summary>How far the job is.</summary>
    public Progress Progress()
    {
        lock (gate)
        {
            Native.Check(Native.JobProgress(handle, out var progress));
            return Native.Result<Progress>(progress);
        }
    }

    /// <summary>Asks the job to stop; waiting for it then throws an error of
    /// the kind <see cref="ErrorKind.Cancelled"/>.</summary>
    public void Cancel()
    {
        lock (gate)
        {
            Native.Check(Native.JobCancel(handle));
        }
    }

    /// <summary>Waits for the result, which can be asked for again. When
    /// <paramref name="timeout"/> passes first, throws a
    /// <see cref="TimeoutException"/>, and the job goes on.</summary>
    public T Wait(TimeSpan? timeout = null)
    {
        var watch = Stopwatch.StartNew();
        for (var pause = 1; !Poll(); pause = NextPause(pause))
        {
            if (timeout is { } limit && watch.Elapsed >= limit)
            {
                throw new TimeoutException("the job is still running");
            }
            Thread.Sleep(pause);
        }
        return Outcome();
    }

    /// <summary>Waits for the result without holding a thread, and reports the
    /// progress about every <paramref name="interval"/> (200 ms by default).
    /// When <paramref name="cancellationToken"/> is cancelled first, cancels
    /// the job and throws an <see cref="OperationCanceledException"/>.</summary>
    public async Task<T> WaitAsync(
        IProgress<Progress>? progress = null,
        TimeSpan? interval = null,
        CancellationToken cancellationToken = default
    )
    {
        var every = interval ?? TimeSpan.FromMilliseconds(200);
        long? shown = null;
        for (var pause = 1; ; pause = NextPause(pause))
        {
            if (progress is not null && (shown is not { } at || Stopwatch.GetElapsedTime(at) >= every))
            {
                progress.Report(Progress());
                shown = Stopwatch.GetTimestamp();
            }
            if (Poll())
            {
                return Outcome();
            }
            try
            {
                await Task.Delay(pause, cancellationToken).ConfigureAwait(false);
            }
            catch (OperationCanceledException)
            {
                Cancel();
                throw;
            }
        }
    }

    /// <summary>Releases the job; one that still runs is cancelled and waited for.</summary>
    public void Dispose() => handle.Dispose();

    // Looks often at first, so that a short job is not made longer.
    private static int NextPause(int pause) => Math.Min(pause * 2, 50);

    /// <summary>Whether the job ended. The library gives its result or error
    /// once, so it is kept.</summary>
    private bool Poll()
    {
        lock (gate)
        {
            if (done)
            {
                return true;
            }
            var code = Native.JobWait(handle, 0, out var text);
            if (code == Native.Pending)
            {
                return false;
            }
            done = true;
            try
            {
                Native.Check(code);
                result = Native.Result<T>(text);
            }
            catch (ApeironException e)
            {
                error = e;
            }
            return true;
        }
    }

    private T Outcome() =>
        error is null ? result : throw new ApeironException(error.Code, error.Kind, error.Message, error.Path);
}
