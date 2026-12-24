using System.Collections.Concurrent;
using System.Runtime.CompilerServices;
using System.Security.Cryptography;
using System.Text.Json;

namespace Spoke.Smoke;

internal static class Expect
{
    public static void That(bool condition, string scenario, [CallerLineNumber] int line = 0)
    {
        if (!condition) throw new InvalidOperationException($"{scenario} (line {line})");
    }

    public static async Task Fails(string code, Func<Task> work, [CallerLineNumber] int line = 0)
    {
        try { await work(); }
        catch (MailException e) when (e.Code == code) { return; }
        catch (MailException e) { throw new InvalidOperationException($"Expected {code}, got {e.Code} (line {line})"); }
        throw new InvalidOperationException($"Expected {code}, got success (line {line})");
    }

    public static async Task Canceled(Task work, [CallerLineNumber] int line = 0)
    {
        try { await work; }
        catch (OperationCanceledException) { return; }
        throw new InvalidOperationException($"Expected cancellation (line {line})");
    }
}

// One thread with a queue, like the window's dispatcher. Continuations and control events interleave in posting order.
internal sealed class Dispatcher : SynchronizationContext
{
    private readonly BlockingCollection<(SendOrPostCallback Run, object? State)> queue = [];
    public override void Post(SendOrPostCallback run, object? state)
    {
        // Work a test left behind has nowhere to continue once its window is gone.
        try { queue.Add((run, state)); }
        catch (InvalidOperationException) { }
    }

    public static void Run(Func<Task> work)
    {
        var context = new Dispatcher();
        SetSynchronizationContext(context);
        var task = work();
        task.ContinueWith(_ => context.queue.CompleteAdding(), TaskScheduler.Default);
        foreach (var (run, state) in context.queue.GetConsumingEnumerable()) run(state);
        task.GetAwaiter().GetResult();
    }

    // Returns once everything already queued has run.
    public static async Task Settle()
    {
        for (int i = 0; i < 3; i++)
        {
            var done = new TaskCompletionSource();
            Current!.Post(_ => done.SetResult(), null);
            await done.Task;
        }
    }
}

// Behaves like a WinUI text box: line breaks become \r, a single-line box stops at the first one,
// and TextChanged arrives after the setter has returned, for loaded text as well as for typing.
internal sealed class TextBox(bool lines)
{
    private string text = "";
    public event Action? TextChanged;
    public string Text
    {
        get => text;
        set
        {
            var next = value.Replace("\r\n", "\r").Replace('\n', '\r');
            if (!lines && next.IndexOf('\r') is >= 0 and var end) next = next[..end];
            if (next == text) return;
            text = next;
            SynchronizationContext.Current!.Post(_ => TextChanged?.Invoke(), null);
        }
    }
}

// The composer's wiring without its controls. Autosave runs as soon as an edit is recognized.
internal sealed class Form
{
    public readonly TextBox To = new(false), Subject = new(false), Body = new(true);
    public readonly DraftSession Session;
    public Task Autosave = Task.CompletedTask;
    public int Copies;

    public static async Task<Form> Open(Mail mail, Draft draft) => new(await DraftSession.Open(mail, draft));

    public Form(DraftSession session)
    {
        Session = session;
        Session.Changed += () => Autosave = Session.Flush();
        Session.Copied += () => Copies++;
        Session.Bind(() => To.Text, v => To.Text = v, d => d.To, (d, v) => d with { To = v });
        Session.Bind(() => Subject.Text, v => Subject.Text = v, d => d.Subject, (d, v) => d with { Subject = v });
        Session.Bind(() => Body.Text, v => Body.Text = v, d => d.Body, (d, v) => d with { Body = v }, lines: true);
        foreach (var box in new[] { To, Subject, Body })
            box.TextChanged += Session.Capture;
    }

    public async Task Type(TextBox box, string text)
    {
        box.Text = text;
        await Dispatcher.Settle();
        await Autosave;
    }
}

internal sealed class Clock(long start) : TimeProvider
{
    public long Now { get; set; } = start;
    public override DateTimeOffset GetUtcNow() => DateTimeOffset.FromUnixTimeSeconds(Now);
}

// Records each operation, and can hold one on its worker thread to force a race.
internal class Recorder(IEngine inner) : IEngine
{
    private readonly ConcurrentQueue<(string Op, JsonElement Request)> calls = [];
    public Action<string>? Before { get; set; }
    public bool Closed { get; private set; }
    public (string Op, JsonElement Request)[] Calls => [.. calls];
    public int Count(string op) => calls.Count(c => c.Op == op);
    public void Clear() => calls.Clear();

    public string Call(ulong id, string json)
    {
        using var document = JsonDocument.Parse(json);
        var request = document.RootElement.Clone();
        var op = request.GetProperty("op").GetString()!;
        calls.Enqueue((op, request));
        Before?.Invoke(op);
        return inner.Call(id, json);
    }
    public void Cancel(ulong id) => inner.Cancel(id);
    public void Close() { Closed = true; inner.Close(); }
}

// Scripts provider results that sample mail cannot produce.
internal sealed class Script : IEngine
{
    private readonly ConcurrentDictionary<string, Func<JsonElement, object?>> replies = [];
    public Action<ulong>? Canceled { get; set; }
    public Script On(string op, Func<JsonElement, object?> reply) { replies[op] = reply; return this; }

    public string Call(ulong id, string json)
    {
        using var document = JsonDocument.Parse(json);
        var op = document.RootElement.GetProperty("op").GetString()!;
        try
        {
            var data = replies.TryGetValue(op, out var reply) ? reply(document.RootElement) : throw new MailException("unavailable");
            return data == null ? """{"ok":true,"data":null}""" : $$$"""{"ok":true,"data":{{{Wire.Encode(data)}}}}""";
        }
        catch (MailException e) { return $$"""{"ok":false,"error":"{{e.Code}}"}"""; }
        catch (OperationCanceledException) { return """{"ok":false,"error":"cancelled"}"""; }
    }
    public void Cancel(ulong id) => Canceled?.Invoke(id);
    public void Close() { }
}

// A private directory, key and open sample store in the real library.
internal sealed class Store : IAsyncDisposable
{
    public string Folder { get; } = Directory.CreateTempSubdirectory("spoke-contract-").FullName;
    public Recorder Engine { get; private set; } = null!;
    public Mail Mail { get; private set; } = null!;
    public Account[] Accounts { get; private set; } = [];
    public Account Work => Accounts.Single(a => a.Id == "work");
    private readonly string key = Convert.ToBase64String(RandomNumberGenerator.GetBytes(32));

    public static async Task<Store> Sample()
    {
        var store = new Store();
        await store.Open();
        store.Accounts = await store.Mail.Sample();
        return store;
    }

    private async Task Open()
    {
        var handle = await Task.Run(() => Native.spoke_open(Folder, key));
        if (handle == 0) throw new MailException("storage");
        Engine = new(new NativeEngine(handle));
        Mail = new(Engine);
    }

    // The app was closed and started again.
    public async Task Restart()
    {
        await Mail.DisposeAsync();
        await Open();
    }

    public async ValueTask DisposeAsync()
    {
        await Mail.DisposeAsync();
        Directory.Delete(Folder, true);
    }
}
