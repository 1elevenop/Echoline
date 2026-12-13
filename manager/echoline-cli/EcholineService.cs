using System.Diagnostics;
using System.Reflection;
using System.ServiceProcess;
using Echoline.Core.Service;

namespace Echoline.Cli;

/// <summary>
/// The Echoline Windows service (M9): runs as LocalSystem and changes cables for signed-in users
/// who ask over the named pipe. Started by the service control manager as "echoline.exe service";
/// "echoline service --console" runs the same server in the foreground (admin prompt, for tests).
/// </summary>
public sealed class EcholineService : ServiceBase
{
    /// <summary>Not "Echoline": that is the driver's kernel service (echoline.inx AddService).</summary>
    public const string Name = "EcholineSvc";
    private const string EventSource = "Echoline";

    private CancellationTokenSource? _stop;
    private Task? _server;

    public EcholineService()
    {
        ServiceName = Name;
        CanStop = true;
        CanShutdown = true;
        AutoLog = false;   // we write our own entries under EventSource
    }

    public static string FileVersion =>
        typeof(EcholineService).Assembly.GetCustomAttribute<AssemblyInformationalVersionAttribute>()?.InformationalVersion.Split('+')[0] ?? "?";

    /// <summary>Starts the pipe server. Throws if the pipe name is already taken.</summary>
    public static (Task Server, CancellationTokenSource Stop) Start(Action<string> log)
    {
        var updater = new ServiceUpdater(typeof(EcholineService).Assembly.GetName().Version ?? new Version(0, 0), Environment.ProcessPath);
        var dispatcher = new ServiceDispatcher(new CableManagerOps(updater), serviceVersion: FileVersion);
        var server = new PipeServer(ServiceProtocol.PipeName, dispatcher.Handle, log: log);
        var stop = new CancellationTokenSource();
        // RunAsync creates the first pipe instance before its first await, so a taken name throws here.
        var task = server.RunAsync(stop.Token);
        if (task.IsFaulted) task.GetAwaiter().GetResult();
        return (task, stop);
    }

    protected override void OnStart(string[] args)
    {
        try
        {
            ServiceUpdater.CleanUp();   // what an earlier update left behind
            (_server, _stop) = Start(msg => Log(msg, EventLogEntryType.Information));
            Log($"Echoline service {FileVersion} started; pipe \\\\.\\pipe\\{ServiceProtocol.PipeName}.", EventLogEntryType.Information);
        }
        catch (Exception e)
        {
            Log($"Echoline service could not start: {e.Message}", EventLogEntryType.Error);
            throw;
        }
    }

    protected override void OnStop() => StopServer();
    protected override void OnShutdown() => StopServer();

    private void StopServer()
    {
        _stop?.Cancel();
        try { _server?.Wait(TimeSpan.FromSeconds(10)); } catch (AggregateException) { }
        Log("Echoline service stopped.", EventLogEntryType.Information);
    }

    private static void Log(string message, EventLogEntryType type)
    {
        try
        {
            if (!EventLog.SourceExists(EventSource)) EventLog.CreateEventSource(EventSource, "Application");
            EventLog.WriteEntry(EventSource, message, type);
        }
        catch (Exception) { }   // logging must never stop the service
    }

    /// <summary>"echoline service": run under the service control manager.</summary>
    public static int RunAsService()
    {
        // Started by the service control manager: as LocalSystem (our case; that token has no SERVICE group) or
        // under another account with the SERVICE group (S-1-5-6). Environment.UserInteractive is not enough: it is
        // also false in a remote PowerShell session.
        using var me = System.Security.Principal.WindowsIdentity.GetCurrent();
        bool underScm = me.IsSystem || me.Groups?
            .Any(g => g is System.Security.Principal.SecurityIdentifier s && s.IsWellKnown(System.Security.Principal.WellKnownSidType.ServiceSid)) == true;
        if (!underScm)
        {
            Console.Error.WriteLine("echoline: 'service' is started by Windows as the EcholineSvc service (Install.ps1 registers it). " +
                                    "To run it in this window instead, use 'echoline service --console' from an Administrator prompt.");
            return 1;
        }
        Run(new EcholineService());
        return 0;
    }

    /// <summary>"echoline service --console": run in the foreground until Ctrl+C, logging to the console.</summary>
    public static int RunInConsole()
    {
        Task server;
        CancellationTokenSource stop;
        try { (server, stop) = Start(msg => Console.WriteLine($"{DateTime.Now:HH:mm:ss} {msg}")); }
        catch (Exception e)
        {
            Console.Error.WriteLine($"echoline: cannot open the service pipe ({e.Message}). Is the Echoline service already running?");
            return 1;
        }
        Console.WriteLine($"Echoline service {FileVersion} running in this window on \\\\.\\pipe\\{ServiceProtocol.PipeName}. Ctrl+C stops it.");
        Console.CancelKeyPress += (_, e) => { e.Cancel = true; stop.Cancel(); };
        try { server.GetAwaiter().GetResult(); } catch (OperationCanceledException) { }
        return 0;
    }
}
