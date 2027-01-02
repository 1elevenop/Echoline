using System.IO.Pipes;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Text;

namespace Echoline.Core.Service;

/// <summary>
/// The service's named pipe. Each connection carries one request line and gets one response
/// line. A few connections can wait at once; the handler (the dispatcher) runs them one at a time.
/// </summary>
public sealed class PipeServer
{
    /// <summary>Connections that can be open at once (each costs one pipe instance).</summary>
    public const int MaxInstances = 4;

    private readonly string _pipeName;
    private readonly Func<string, string> _handle;
    private readonly TimeSpan _readTimeout;
    private readonly Action<string>? _log;
    private readonly PipeSecurity? _security;

    /// <param name="handle">Request line in, response line out. Must not throw.</param>
    /// <param name="readTimeout">How long a client may take to send its request before it is dropped.</param>
    /// <param name="log">Called with one line per request (who asked, what, the result) and per error.</param>
    /// <param name="security">The pipe ACL. Null uses <see cref="BuildSecurity"/>, as the service does.</param>
    public PipeServer(string pipeName, Func<string, string> handle, TimeSpan? readTimeout = null, Action<string>? log = null, PipeSecurity? security = null)
    {
        _pipeName = pipeName;
        _handle = handle;
        _readTimeout = readTimeout ?? TimeSpan.FromSeconds(10);
        _log = log;
        _security = security;
    }

    /// <summary>
    /// SYSTEM and Administrators: full control. Signed-in (interactive) users: read and write.
    /// Network logons: denied. Service, batch and anonymous logons have none of these and get no access.
    /// </summary>
    public static PipeSecurity BuildSecurity()
    {
        var s = new PipeSecurity();
        s.AddAccessRule(new PipeAccessRule(new SecurityIdentifier(WellKnownSidType.LocalSystemSid, null), PipeAccessRights.FullControl, AccessControlType.Allow));
        s.AddAccessRule(new PipeAccessRule(new SecurityIdentifier(WellKnownSidType.BuiltinAdministratorsSid, null), PipeAccessRights.FullControl, AccessControlType.Allow));
        s.AddAccessRule(new PipeAccessRule(new SecurityIdentifier(WellKnownSidType.InteractiveSid, null), PipeAccessRights.ReadWrite | PipeAccessRights.Synchronize, AccessControlType.Allow));
        s.AddAccessRule(new PipeAccessRule(new SecurityIdentifier(WellKnownSidType.NetworkSid, null), PipeAccessRights.FullControl, AccessControlType.Deny));
        return s;
    }

    /// <summary>Serves until <paramref name="stop"/> is cancelled. Throws if another process already owns the pipe name.</summary>
    public async Task RunAsync(CancellationToken stop)
    {
        var security = _security ?? BuildSecurity();
        // The first instance is created here, synchronously, so a name squatter is reported to the caller.
        var first = Create(security, firstInstance: true);
        var listeners = new List<Task>();
        for (int i = 0; i < MaxInstances; i++)
        {
            var pipe = i == 0 ? first : Create(security, firstInstance: false);
            listeners.Add(Task.Run(() => ListenAsync(pipe, security, stop), CancellationToken.None));
        }
        await Task.WhenAll(listeners).ConfigureAwait(false);
    }

    private NamedPipeServerStream Create(PipeSecurity security, bool firstInstance) =>
        NamedPipeServerStreamAcl.Create(_pipeName, PipeDirection.InOut, MaxInstances, PipeTransmissionMode.Byte,
            PipeOptions.Asynchronous | (firstInstance ? PipeOptions.FirstPipeInstance : PipeOptions.None),
            inBufferSize: 0, outBufferSize: 0, security);

    // One listener per pipe instance: wait for a client, serve it, then make a fresh instance.
    private async Task ListenAsync(NamedPipeServerStream pipe, PipeSecurity security, CancellationToken stop)
    {
        while (!stop.IsCancellationRequested)
        {
            try
            {
                await pipe.WaitForConnectionAsync(stop).ConfigureAwait(false);
                await ServeAsync(pipe, stop).ConfigureAwait(false);
            }
            catch (OperationCanceledException) when (stop.IsCancellationRequested) { }
            catch (Exception e) { _log?.Invoke($"Pipe error: {e.Message}"); }
            finally { pipe.Dispose(); }
            if (stop.IsCancellationRequested) break;
            try { pipe = Create(security, firstInstance: false); }
            catch (Exception e)
            {
                _log?.Invoke($"Cannot create a pipe instance: {e.Message}");
                try { await Task.Delay(1000, stop).ConfigureAwait(false); } catch (OperationCanceledException) { break; }
                continue;   // `pipe` is disposed: the next WaitForConnectionAsync throws and we retry
            }
        }
    }

    private async Task ServeAsync(NamedPipeServerStream pipe, CancellationToken stop)
    {

        string? request;
        using (var readCts = CancellationTokenSource.CreateLinkedTokenSource(stop))
        {
            readCts.CancelAfter(_readTimeout);
            try { request = await ReadLineAsync(pipe, ServiceProtocol.MaxLineBytes, readCts.Token).ConfigureAwait(false); }
            catch (OperationCanceledException) when (!stop.IsCancellationRequested)
            {
                _log?.Invoke($"A client sent no request within {_readTimeout.TotalSeconds:0} s; dropped.");
                return;
            }
        }

        string user = ClientName(pipe);

        string response = request == null
            ? ServiceProtocol.Serialize(ServiceResponse.Fail("The request is too long or incomplete."))
            : _handle(request);
        _log?.Invoke($"{user}: {Summarize(request)} -> {Summarize(response)}");

        byte[] bytes = Encoding.UTF8.GetBytes(response + "\n");
        await pipe.WriteAsync(bytes, stop).ConfigureAwait(false);
        await pipe.FlushAsync(stop).ConfigureAwait(false);
        try { pipe.WaitForPipeDrain(); } catch (IOException) { }   // the client may already have gone
    }

    /// <summary>
    /// Reads bytes up to '\n' (not included). Returns null if the line passes <paramref name="maxBytes"/>
    /// or the stream ends first.
    /// </summary>
    public static async Task<string?> ReadLineAsync(Stream s, int maxBytes, CancellationToken ct)
    {
        var buf = new MemoryStream();
        var chunk = new byte[4096];
        while (true)
        {
            int n = await s.ReadAsync(chunk, ct).ConfigureAwait(false);
            if (n == 0) return null;
            int nl = Array.IndexOf(chunk, (byte)'\n', 0, n);
            buf.Write(chunk, 0, nl < 0 ? n : nl);
            if (buf.Length > maxBytes) return null;
            if (nl >= 0) return Encoding.UTF8.GetString(buf.GetBuffer(), 0, (int)buf.Length).TrimEnd('\r');
        }
    }

    /// <summary>
    /// Who is on the other end, for the log only: the owner of the client process and its PID.
    /// (Impersonating the client would depend on the impersonation level the client allows.)
    /// </summary>
    private static string ClientName(NamedPipeServerStream pipe)
    {
        if (!GetNamedPipeClientProcessId(pipe.SafePipeHandle, out uint pid)) return "?";
        try
        {
            using var proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid);
            if (proc.IsInvalid || !OpenProcessToken(proc, TOKEN_QUERY, out var token)) return $"? (pid {pid})";
            using (token)
            using (var id = new WindowsIdentity(token.DangerousGetHandle()))
                return $"{id.Name} (pid {pid})";
        }
        catch (Exception) { return $"? (pid {pid})"; }
    }

    private const uint PROCESS_QUERY_LIMITED_INFORMATION = 0x1000, TOKEN_QUERY = 0x0008;

    [System.Runtime.InteropServices.DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool GetNamedPipeClientProcessId(Microsoft.Win32.SafeHandles.SafePipeHandle pipe, out uint clientProcessId);

    [System.Runtime.InteropServices.DllImport("kernel32.dll", SetLastError = true)]
    private static extern Microsoft.Win32.SafeHandles.SafeProcessHandle OpenProcess(uint access, bool inherit, uint pid);

    [System.Runtime.InteropServices.DllImport("advapi32.dll", SetLastError = true)]
    private static extern bool OpenProcessToken(Microsoft.Win32.SafeHandles.SafeProcessHandle process, uint access,
                                                out Microsoft.Win32.SafeHandles.SafeAccessTokenHandle token);

    private static string Summarize(string? line) =>
        line == null ? "(nothing)" : line.Length <= 300 ? line : line[..300] + "…";
}

/// <summary>Client side: sends one request to the service and waits for its response.</summary>
public static class ServiceClient
{
    /// <summary>Thrown when the service is not running or does not answer.</summary>
    public sealed class UnavailableException(string message, Exception? inner = null) : Exception(message, inner);

    /// <param name="timeout">How long to wait for the answer. Changes can take a while: a restart waits for the endpoints.</param>
    public static ServiceResponse Send(ServiceRequest request, TimeSpan? timeout = null, string pipeName = ServiceProtocol.PipeName)
    {
        var wait = timeout ?? TimeSpan.FromMinutes(2);
        using var cts = new CancellationTokenSource(wait);
        try
        {
            using var pipe = new NamedPipeClientStream(".", pipeName, PipeDirection.InOut, PipeOptions.Asynchronous,
                                                       TokenImpersonationLevel.Identification);
            pipe.Connect(5000);
            byte[] bytes = Encoding.UTF8.GetBytes(ServiceProtocol.Serialize(request) + "\n");
            pipe.WriteAsync(bytes, cts.Token).AsTask().GetAwaiter().GetResult();
            pipe.Flush();
            string? line = PipeServer.ReadLineAsync(pipe, ServiceProtocol.MaxLineBytes, cts.Token).GetAwaiter().GetResult();
            if (line == null) throw new UnavailableException("The Echoline service closed the connection without answering.");
            return ServiceProtocol.ParseResponse(line);
        }
        catch (TimeoutException e) { throw new UnavailableException("The Echoline service is not running.", e); }
        catch (UnauthorizedAccessException e) { throw new UnavailableException("The Echoline service refused the connection (only signed-in users may use it).", e); }
        catch (OperationCanceledException e) { throw new UnavailableException($"The Echoline service did not answer within {wait.TotalSeconds:0} s.", e); }
        catch (IOException e) { throw new UnavailableException($"Lost the connection to the Echoline service: {e.Message}", e); }
        catch (ProtocolException e) { throw new UnavailableException($"The Echoline service sent an answer this version cannot read: {e.Message}", e); }
    }
}
