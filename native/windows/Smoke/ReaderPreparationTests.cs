using Spoke.Desktop;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class ReaderPreparationTests
{
    private const string Prefix = "📬\r\n ", Url = "https://example.org/read";
    private const string Body = Prefix + Url + "\n" + Url + " tail";
    private const int FirstLink = 5;
    private static readonly ThreadKey Key = new("a", "t");

    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("reader preparation uses the decoding worker", Worker),
        ("reader preparation skips plain, reused and collapsed bodies", Lazy),
        ("prepared reader parts preserve UTF-16 text and formatting", Ranges),
        ("prepared reader parts belong to one message instance", Changed),
        ("prepared reader parts keep composer originals inert", Composer),
        ("thread switches cancel reader preparation", Switch),
        ("cancellation during preparation drops the reader result", Preparing)
    ];

    private static object Data(string id, string folder = "inbox", string thread = "t", string body = Body,
        bool styled = true, int linkStart = FirstLink) => new
    {
        accountId = "a", threadId = thread, id, revision = "r1", folder, body,
        bodyRuns = styled ? new BodyRun[] { new(0, 2, BodyRun.Bold | BodyRun.Heading), new(Prefix.Length + 2, 7, BodyRun.Italic) } : [],
        webLinks = linkStart >= 0 ? new WebLink[] { new(linkStart, Url.Length, "example.org", Url) } : []
    };

    private static Message Read(string id = "m", string body = Body, int linkStart = FirstLink) =>
        Wire.Decode<Message>(Wire.Encode(new { ok = true, data = Data(id, body: body, linkStart: linkStart) }));

    private static async Task Worker()
    {
        int dispatcher = Environment.CurrentManagedThreadId, engineThread = 0, preparedThread = 0;
        await using var mail = new Mail(new Script().On("thread", _ =>
        {
            engineThread = Environment.CurrentManagedThreadId;
            return new[] { Data("earlier"), Data("latest"), Data("draft", "drafts") };
        }));
        ReaderMessages? prepared = null;
        var messages = await mail.Thread(Key, default, items =>
        {
            preparedThread = Environment.CurrentManagedThreadId;
            prepared = ReaderMessages.Prepare(items, _ => false);
        });
        That(preparedThread != dispatcher && preparedThread == engineThread,
            "Decoding and preparation share the engine worker without another queue hop");
        That(prepared != null && ReferenceEquals(prepared.Items, messages) && prepared.Newest == 1,
            "A trailing draft does not replace the latest mail");
        That(prepared!.BodyAt(0) == null && prepared.BodyAt(1) is { CanReview: true } &&
            prepared.BodyAt(2) is { CanReview: false }, "Only displayed full bodies are prepared, including the trailing draft");
        That(ReferenceEquals(prepared.BodyAt(1)!.Message, messages[1]) &&
            ReferenceEquals(prepared.BodyAt(2)!.Message, messages[2]), "Prepared parts keep the exact decoded message instances");
    }

    private static Task Lazy()
    {
        var earlier = Read("earlier");
        var latest = Read("latest");
        var draft = Read("draft") with { Folder = "drafts" };
        List<string> considered = [];
        var prepared = ReaderMessages.Prepare([earlier, latest, draft], message =>
        {
            considered.Add(message.Id);
            return true;
        });
        That(considered.SequenceEqual(["latest", "draft"]) && prepared.Bodies.Length == 0,
            "Panels accepted for reuse need no prepared arrays, and history is never inspected for preparation");
        var plain = latest with { Body = "Plain", BodyRuns = [], WebLinks = default };
        var unstyled = ReaderMessages.Prepare([plain], _ => throw new InvalidOperationException("Plain body needs no reuse check"));
        That(unstyled.Bodies.Length == 0 && unstyled.BodyAt(0) == null, "A plain body keeps its direct text path");
        var empty = ReaderMessages.Prepare([], _ => throw new InvalidOperationException("Empty thread has no body"));
        That(empty.Newest == -1 && empty.BodyAt(0) == null, "An empty thread has no prepared message");
        That(ReaderMessages.NewestIndex([draft]) == 0, "A draft-only conversation keeps its existing newest rule");
        return Task.CompletedTask;
    }

    private static Task Ranges()
    {
        var message = Read();
        var prepared = ReaderMessages.Prepare([message], _ => false).BodyAt(0)!;
        var rendering = ReaderBody.PartsFor(message, true, prepared, out bool canReview);
        That(canReview && ReferenceEquals(rendering, prepared.Parts), "The displayed instance consumes the materialized array directly");
        var fallback = ReaderBody.PartsFor(message, true, null, out bool fallbackCanReview).ToArray();
        That(fallbackCanReview == canReview && prepared.Parts.SequenceEqual(fallback), "Prepared and fallback rendering make the same decision");
        That(string.Concat(prepared.Parts.Select(p => p.Text)) == Body &&
            prepared.Parts.SelectMany(p => Enumerable.Repeat(p.Style, p.Text.Length)).SequenceEqual(
                message.BodyParts().SelectMany(p => Enumerable.Repeat(p.Style, p.Text.Length))),
            "Surrogate pairs, whitespace and styles survive materialization");
        int?[] expected = new int?[Body.Length];
        Array.Fill(expected, 0, Prefix.Length, Url.Length);
        That(prepared.Parts.SelectMany(p => Enumerable.Repeat(p.LinkIndex, p.Text.Length)).SequenceEqual(expected),
            "Link ranges retain exact UTF-16 offsets across styled runs");
        var invalid = message with { BodyRuns = [new(1, 1, BodyRun.Bold)], WebLinks = default };
        var invalidBody = ReaderMessages.Prepare([invalid], _ => false).BodyAt(0)!;
        That(!invalidBody.CanReview && invalidBody.Parts is [(Body, 0, null)],
            "Malformed formatting still falls back to one literal body");
        return Task.CompletedTask;
    }

    private static Task Changed()
    {
        var message = Read();
        var prepared = ReaderMessages.Prepare([message], _ => false).BodyAt(0)!;
        var moved = Read(linkStart: Prefix.Length + Url.Length + 1);
        Message[] replacements =
        [
            message with { }, message with { Revision = "r2" }, message with { AccountId = "other" },
            message with { ThreadId = "other" }, moved
        ];
        foreach (var current in replacements)
        {
            var actual = ReaderBody.PartsFor(current, true, prepared, out bool canReview);
            var expected = MessageLinks.ReaderParts(current, true, out bool expectedCanReview).ToArray();
            That(!ReferenceEquals(actual, prepared.Parts) && canReview == expectedCanReview && actual.SequenceEqual(expected),
                "A different instance must render its own metadata even when the body text is identical");
        }
        That(message.Body == moved.Body && !message.WebLinks.Equals(moved.WebLinks) &&
            !prepared.Parts.SequenceEqual(MessageLinks.ReaderParts(moved, true)), "Moving a link alone changes its clickable range");
        That(MessageLinks.Resolve(message, moved, 0) == null &&
            MessageLinks.Resolve(message, message with { Revision = "r2" }, 0) == null,
            "Prepared display data does not authorize a stale link action");
        return Task.CompletedTask;
    }

    private static Task Composer()
    {
        var message = Read();
        var prepared = ReaderMessages.Prepare([message], _ => false).BodyAt(0)!;
        var original = ReaderBody.PartsFor(message, false, prepared, out bool canReview).ToArray();
        That(!canReview && original.All(p => p.LinkIndex == null) &&
            original.SequenceEqual(MessageLinks.ReaderParts(message, false)), "A composer bypasses prepared reader links and keeps formatting");
        return Task.CompletedTask;
    }

    private static async Task Switch()
    {
        var started = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        using var release = new ManualResetEventSlim();
        int stalePreparations = 0;
        await using var mail = new Mail(new Script().On("thread", request =>
        {
            string thread = request.GetProperty("threadId").GetString()!;
            if (thread == Key.ThreadId)
            {
                started.SetResult();
                That(release.Wait(TimeSpan.FromSeconds(10)), "The earlier thread was released");
            }
            return new[] { Data(thread, thread: thread) };
        }));
        var slot = new QuerySlot();
        var previous = slot.Start();
        CancellationTokenSource? current = null;
        var stale = mail.Thread(Key, previous.Token, _ => stalePreparations++);
        try
        {
            await started.Task;
            var next = slot.Start();
            current = next;
            ReaderMessages? prepared = null;
            await mail.Thread(new("a", "next"), next.Token,
                items => prepared = ReaderMessages.Prepare(items, _ => false, next.Token));
            release.Set();
            await Canceled(stale);
            That(stalePreparations == 0 && !slot.Active(previous) && slot.Active(current) &&
                prepared?.Items is [{ ThreadId: "next" }], "A canceled read cannot prepare or replace the next thread");
        }
        finally
        {
            release.Set();
            try { await stale; } catch (OperationCanceledException) { }
            slot.Finish(previous);
            if (current != null) slot.Finish(current);
        }
    }

    private static async Task Preparing()
    {
        var started = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        using var release = new ManualResetEventSlim();
        await using var mail = new Mail(new Script().On("thread", _ => new[] { Data("latest") }));
        var slot = new QuerySlot();
        var previous = slot.Start();
        CancellationTokenSource? current = null;
        ReaderMessages? prepared = null;
        var stale = mail.Thread(Key, previous.Token, items => prepared = ReaderMessages.Prepare(items, _ =>
        {
            started.SetResult();
            That(release.Wait(TimeSpan.FromSeconds(10)), "Preparation was released");
            return false;
        }, previous.Token));
        try
        {
            await started.Task;
            current = slot.Start();
            release.Set();
            await Canceled(stale);
            That(prepared == null && !slot.Active(previous) && slot.Active(current), "Cancellation during preparation publishes no result");
        }
        finally
        {
            release.Set();
            try { await stale; } catch (OperationCanceledException) { }
            slot.Finish(previous);
            if (current != null) slot.Finish(current);
        }
    }
}
