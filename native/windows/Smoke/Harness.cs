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
            Select(0, 0);
            SynchronizationContext.Current!.Post(_ => TextChanged?.Invoke(), null);
        }
    }

    public int SelectionStart { get; private set; }
    public int SelectionLength { get; private set; }
    public void Select(int start, int length) => (SelectionStart, SelectionLength) = (start, length);
    // Replaces the selection, or inserts at the cursor. The new text stays selected.
    public string SelectedText
    {
        set
        {
            int start = SelectionStart;
            Text = text[..start] + value + text[(start + SelectionLength)..];
            Select(start, value.Length);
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

    public static async Task<Form> Open(Mail mail, Draft draft, bool stored = false) => new(await DraftSession.Open(mail, draft, stored));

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

    public async Task Insert(Snippet snippet)
    {
        Session.Insert(snippet, text =>
        {
            int at = Body.SelectionStart;
            Body.SelectedText = text;
            Body.Select(at + text.Length, 0);
        });
        await Dispatcher.Settle();
        await Autosave;
    }
}

// The stand-in cipher only separates purposes. Windows DPAPI is not available to these tests.
internal static class StandIn
{
    public static byte[] Mask(byte[] data, byte[] purpose)
    {
        var tag = SHA256.HashData(purpose);
        return [.. tag, .. data.Select((b, i) => (byte)(b ^ tag[i % 32]))];
    }
    private static byte[] Unmask(byte[] data, byte[] purpose)
    {
        var tag = SHA256.HashData(purpose);
        if (data.Length < 32 || !data.AsSpan(0, 32).SequenceEqual(tag)) throw new CryptographicException("Not protected for this purpose");
        return data[32..].Select((b, i) => (byte)(b ^ tag[i % 32])).ToArray();
    }

    public static async Task WithVault(Func<string, Vault, Task> test)
    {
        var root = Directory.CreateTempSubdirectory("spoke-vault-").FullName;
        try { await test(root, new Vault(root, Mask, Unmask)); }
        finally { Directory.Delete(root, true); }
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
    // Only scripted server requests use synthetic passwords. Never retain model or native requests here.
    public string CallBytes(ulong id, byte[] json)
    {
        if (inner is Script)
        {
            using var document = JsonDocument.Parse(json.AsMemory(0, Array.IndexOf(json, (byte)0)));
            var request = document.RootElement;
            if (request.TryGetProperty("appPassword", out _)) Record(request);
        }
        return inner.CallBytes(id, json);
    }

    public string Call(ulong id, string json)
    {
        using var document = JsonDocument.Parse(json);
        Record(document.RootElement);
        return inner.Call(id, json);
    }
    private void Record(JsonElement request)
    {
        var op = request.GetProperty("op").GetString()!;
        calls.Enqueue((op, request.Clone()));
        Before?.Invoke(op);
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
        return Reply(document);
    }

    public string CallBytes(ulong id, byte[] json)
    {
        using var document = JsonDocument.Parse(json.AsMemory(0, Array.IndexOf(json, (byte)0)));
        return Reply(document);
    }

    private string Reply(JsonDocument document)
    {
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
    private readonly byte[] key = RandomNumberGenerator.GetBytes(32);

    public static async Task<Store> Sample()
    {
        var store = new Store();
        await store.Open();
        store.Accounts = await store.Mail.Sample();
        return store;
    }

    private async Task Open()
    {
        Engine = new(await OpenNative(Folder, key));
        Mail = new(Engine);
    }

    internal static async Task<NativeEngine> OpenNative(string folder, byte[] key)
    {
        var handle = await Native.WithKey(key, bytes => Native.spoke_open(folder, bytes));
        if (handle == 0) throw new MailException("storage");
        return new NativeEngine(handle);
    }

    // The app was closed and started again.
    public async Task Restart()
    {
        await Mail.DisposeAsync();
        await Open();
    }

    public async ValueTask DisposeAsync()
    {
        CryptographicOperations.ZeroMemory(key);
        await Mail.DisposeAsync();
        Directory.Delete(Folder, true);
    }
}
