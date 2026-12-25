using System.Collections.Concurrent;
using System.IO.Ports;
using System.Text;

namespace RigWake.Setup;

/// <summary>
/// The USB console link to the box (115200 8N1). One command at a time.
/// Nothing that passes through it is logged or kept.
/// </summary>
internal sealed class BoxLink : IDisposable
{
    private readonly SerialPort port;
    private readonly BlockingCollection<string> lines = new();
    private readonly Lock sendLock = new();

    private BoxLink(SerialPort port)
    {
        this.port = port;
        new Thread(ReadLoop) { IsBackground = true, Name = "box reader" }.Start();
    }

    /// <summary>
    /// Opens the port with DTR and RTS off (DTR on with RTS off would hold GPIO0 low,
    /// and the next reset would enter download mode). Opening can still reset the
    /// board, so this waits up to 2 s for its boot banner.
    /// </summary>
    public static BoxLink Open(string portName)
    {
        var port = new SerialPort(portName, 115200, Parity.None, 8, StopBits.One)
        {
            DtrEnable = false,
            RtsEnable = false,
            NewLine = "\n",
            Encoding = Encoding.Latin1,
            ReadTimeout = 200,
            WriteTimeout = 2000,
        };
        try
        {
            port.Open();
        }
        catch
        {
            port.Dispose();
            throw;
        }
        var link = new BoxLink(port);
        var deadline = Environment.TickCount64 + 2000;
        while (true)
        {
            var left = deadline - Environment.TickCount64;
            if (left <= 0 || !link.lines.TryTake(out var line, (int)left)) break;
            if (line.Contains("RigWake ready", StringComparison.Ordinal)) break;
        }
        return link;
    }

    /// <summary>
    /// Sends one line and returns the box's reply lines (events left out), up to
    /// and including the one <paramref name="isLast"/> picks.
    /// </summary>
    /// <exception cref="TimeoutException">No complete reply in time.</exception>
    /// <exception cref="IOException">The box was unplugged.</exception>
    public IReadOnlyList<string> Send(string line, Func<string, bool> isLast, TimeSpan timeout)
    {
        if (!BoxProtocol.IsSafeLine(line)) throw new ArgumentException("Refusing: a command must be one line of plain ASCII text.");
        lock (sendLock)
        {
            while (lines.TryTake(out _))
            {
            }
            port.Write(line + "\n");
            var reply = new List<string>();
            var deadline = Environment.TickCount64 + (long)timeout.TotalMilliseconds;
            while (true)
            {
                var left = deadline - Environment.TickCount64;
                if (left <= 0) throw new TimeoutException("The box didn't answer in time.");
                if (!lines.TryTake(out var got, (int)Math.Min(left, 500)))
                {
                    if (lines.IsCompleted) throw new IOException("The box was unplugged.");
                    continue;
                }
                if (BoxProtocol.IsEvent(got)) continue;
                reply.Add(got);
                if (isLast(got)) return reply;
            }
        }
    }

    public Task<IReadOnlyList<string>> SendAsync(string line, Func<string, bool> isLast, TimeSpan timeout) =>
        Task.Run(() => Send(line, isLast, timeout));

    private void ReadLoop()
    {
        try
        {
            while (port.IsOpen)
            {
                try
                {
                    lines.Add(port.ReadLine().TrimEnd('\r'));
                }
                catch (TimeoutException)
                {
                }
            }
        }
        catch (Exception)
        {
            // The top of this thread: unplugged, closed or cancelled. Send sees the finished collection.
        }
        finally
        {
            lines.CompleteAdding();
        }
    }

    /// <summary>Closes the port. Never throws, even after the box was pulled out.</summary>
    public void Dispose()
    {
        try
        {
            port.Dispose();
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or InvalidOperationException)
        {
        }
    }
}
