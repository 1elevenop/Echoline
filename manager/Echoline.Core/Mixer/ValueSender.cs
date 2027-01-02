namespace Echoline.Core.Mixer;

/// <summary>
/// Sends values to the engine on its own thread. While a fader moves, only the newest value of
/// each name is sent, at most about 30 times a second, so a slow engine never makes the app wait.
/// </summary>
public sealed class ValueSender : IDisposable
{
    private readonly Action<string, double> _send;
    private readonly Action<Exception> _failed;
    private readonly TimeSpan _pause;
    private readonly object _gate = new();
    private Dictionary<string, double> _waiting = [];
    private readonly Thread _thread;
    private bool _busy, _stop;

    public ValueSender(Action<string, double> send, Action<Exception> failed, TimeSpan? pause = null)
    {
        _send = send;
        _failed = failed;
        _pause = pause ?? TimeSpan.FromMilliseconds(33);
        _thread = new Thread(Run) { IsBackground = true, Name = "Echoline mixer values" };
        _thread.Start();
    }

    public void Queue(string name, double value)
    {
        lock (_gate)
        {
            _waiting[name] = value;
            Monitor.PulseAll(_gate);
        }
    }

    /// <summary>Waits until everything queued so far is sent. False if that took too long.</summary>
    public bool Flush(TimeSpan limit)
    {
        var end = DateTime.UtcNow + limit;
        lock (_gate)
        {
            while (_waiting.Count > 0 || _busy)
            {
                var left = end - DateTime.UtcNow;
                if (left <= TimeSpan.Zero || !Monitor.Wait(_gate, left)) return false;
            }
            return true;
        }
    }

    private void Run()
    {
        while (true)
        {
            Dictionary<string, double> now;
            lock (_gate)
            {
                while (_waiting.Count == 0 && !_stop) Monitor.Wait(_gate);
                if (_waiting.Count == 0) return;
                now = _waiting;
                _waiting = [];
                _busy = true;
            }
            foreach (var (name, value) in now)
            {
                try { _send(name, value); }
                catch (EngineException e) { _failed(e); }
            }
            lock (_gate)
            {
                _busy = false;
                Monitor.PulseAll(_gate);
                if (_stop) continue;
            }
            Thread.Sleep(_pause);
        }
    }

    /// <summary>Sends what still waits, then ends.</summary>
    public void Dispose()
    {
        lock (_gate)
        {
            _stop = true;
            Monitor.PulseAll(_gate);
        }
        _thread.Join(TimeSpan.FromSeconds(2));
    }
}
