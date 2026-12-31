using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class ContactTests
{
    public static async Task Run()
    {
        await ContactRefresh(inline: true);
        await ContactRefresh(inline: false);
        var key = new ThreadKey("work", "current");
        var other = new ContactThread("previous", "Plans", 4_000_000_000, true);
        var reminder = new FollowUp("draft", "revision", 1234, 1, "Sam");
        var profile = new ContactProfile("Sam", "sam@example.org", [other], [reminder]);
        var owner = new Account("work", "gmail", "me@example.org", "Me", ["alias@example.org"], "", false);
        var listed = new Row("work", "current", "Sam", "Plans", "", 10, false, false, 1, false, "", "", "inbox");
        var open = new Message("work", "m", "current", "", "", [], "Sam <SAM@example.org>", "Sam",
            [owner.Email], [], "different@example.org", "Plans", "", 10, false, false, "inbox", [], [], "1");
        var replacement = open with { From = "other@example.org", Revision = "2" };
        var changed = profile with { Email = replacement.From, Recent = [other with { }] };
        var original = ContactSpeaker.From(owner, listed, [open]);
        var refreshed = ContactSpeaker.From(owner, listed, [replacement]);
        That(original?.Matches(profile) == true && original?.Matches(changed) == false &&
            refreshed != original && refreshed?.Matches(changed) == true && refreshed?.Matches(profile) == false,
            "Replacing a message can change its sender without changing its id, thread, name or list row");
        That(ContactSpeaker.From(owner, listed with { Sender = replacement.From }, [open]) == original &&
            ContactSpeaker.From(owner, listed, [replacement with { Id = "reply" }, open]) == refreshed,
            "The open reader wins until it presents the new reply");
        That(ContactSpeaker.From(owner, listed, []) == null &&
            ContactSpeaker.From(owner, listed, [open with { AccountId = "home" }]) == null &&
            ContactSpeaker.From(owner, listed, [open with { ThreadId = "other" }]) == null,
            "An empty or unrelated reader cannot authorize a contact");
        That(ContactSpeaker.From(owner, listed, null)?.Matches(changed, profile.Email) == false &&
            ContactSpeaker.From(owner, listed with { Sender = profile.Email }, null)?.Matches(changed) == false,
            "A name-only refresh cannot replace a presented address, and a listed address must match");
        var view = new ContactView(listed, original, 1, 1, true);
        ContactView View(Row row, ContactSpeaker? speaker, long generation = 1, long selection = 1, bool reading = true) =>
            view.Continue(row, speaker, generation, selection, reading);
        var flagged = View(listed with { Unread = true }, original);
        That(ReferenceEquals(flagged, view) &&
            ReferenceEquals(flagged.Continue(listed with { Starred = true }, original, 1, 1, true), view),
            "Read and star refreshes continue the same contact view");
        foreach (var (next, change) in new[]
        {
            (View(listed, refreshed), "sender"), (View(listed, null), "unidentified sender"),
            (View(listed with { AccountId = "home" }, original), "account"),
            (View(listed with { ThreadId = "other" }, original), "conversation"),
            (View(listed with { Sender = "Other" }, original), "listed name"),
            (View(listed with { At = 11, Count = 2 }, original), "new message"),
            (View(listed, original, generation: 2), "list"), (View(listed, original, selection: 2), "selection"),
            (View(listed, original, reading: false), "reader")
        })
        {
            That(!ReferenceEquals(view, next) && !ReferenceEquals(next.Continue(listed, original, 1, 1, true), view),
                $"A changed {change} ends the contact view, even after returning to the same details");
        }
        That(changed.Recent[0] == other && profile.Owns(other) && !changed.Owns(other),
            "A delayed history action cannot transfer to another contact sharing the same conversation");
        var sent = open with { From = owner.Email, Labels = ["SENT"], To = [owner.Aliases[0], replacement.From] };
        That(ContactSpeaker.From(owner, listed, [sent, replacement with { Labels = ["DRAFT"] },
            replacement with { Folder = "trash" }, open with { From = owner.Aliases[0] }, open]) == original &&
            ContactSpeaker.From(owner, listed, [sent]) == refreshed,
            "A received sender survives sent replies, aliases and hidden messages. Sent-only uses the first external recipient");
        var script = new Script().On("contactContext", request =>
            request.GetProperty("accountId").GetString() == "work" ? profile : null);
        var engine = new Recorder(script);
        await using var mail = new Mail(engine);
        var result = await mail.ContactContext(key);
        That(result is { Name: "Sam", Email: "sam@example.org", Recent: [var row], FollowUps: [var item] } &&
            row == other && item == reminder, "Contact history keeps unread state, 64-bit Unix time and the exact reminder revision");
        That(await mail.ContactContext(new("home", key.ThreadId)) == null, "A thread can have no contact");
        That(engine.Calls.Select(c => c.Request.GetRawText()).SequenceEqual([
            """{"op":"contactContext","accountId":"work","threadId":"current"}""",
            """{"op":"contactContext","accountId":"home","threadId":"current"}"""
        ]), "Contact lookup is mailbox scoped and never fetches or changes a message");

        var older = open with { ThreadId = other.ThreadId, Folder = "archive" };
        var newer = older with { Id = "reply", At = 11, Folder = "inbox", Unread = true };
        script.On("contactMessages", _ => new[] { older, newer });
        engine.Clear();
        await Fails("wrongAccount", () => mail.RelatedMessages(key, changed, other));
        That(await mail.RelatedMessages(key, profile, other) is [{ Id: "reply", Unread: true }, { Id: "m" }] &&
            engine.Calls.Single().Request.GetRawText() ==
                """{"op":"contactMessages","accountId":"work","sourceThreadId":"current","threadId":"previous","email":"sam@example.org"}""",
            "Only the displayed contact's history is requested, newest first in the viewer, without read-state changes");

        var draft = newer with { Id = "draft", Folder = "drafts", At = 12 };
        Message[] cached = [older, newer, draft];
        script.On("thread", _ => cached);
        engine.Clear();
        await Fails("wrongAccount", () => mail.OpenContactConversation(key, changed, other, newer));
        await Fails("wrongAccount", () => mail.OpenContactConversation(key, profile, other, open));
        await Fails("wrongAccount", () => mail.OpenContactConversation(key, profile, other, newer with { AccountId = "home" }));
        await Fails("wrongAccount", () => mail.OpenContactConversation(key, profile, other, draft));
        That(engine.Calls.Length == 0, "A stale history button, different mailbox, original conversation or draft cannot redirect Open");
        Task<Row?> OpenPreview() => mail.OpenContactConversation(key, profile, other, newer);
        That(await OpenPreview() is { AccountId: "work", ThreadId: "previous", Folder: "inbox", At: 11, HasDraft: true, Count: 2 }
            && engine.Calls.Single().Request.GetRawText() == """{"op":"thread","accountId":"work","threadId":"previous"}""",
            "Open reads the exact cached conversation, preserving its draft without opening or changing it");
        foreach (var missing in new Message[][] { [], [draft], [older], [newer with { Revision = "changed" }] })
        {
            cached = missing;
            That(await OpenPreview() == null, "Missing or replaced mail cannot redirect a preview to another reply target");
        }
        cached = [newer with { AccountId = "home" }];
        await Fails("wrongAccount", OpenPreview);
        cached = [newer with { ThreadId = key.ThreadId }];
        await Fails("wrongAccount", OpenPreview);
        await Canceled(mail.OpenContactConversation(key, profile, other, newer, new CancellationToken(true)));

        script.On("contactMessages", _ => Array.Empty<Message>());
        That(await mail.RelatedMessages(key, profile, other) is [], "Stale contact history leaves the viewer empty");
        foreach (var invalid in new[]
        {
            older with { AccountId = "home" }, older with { ThreadId = key.ThreadId }, older with { Id = "" }
        })
        {
            script.On("contactMessages", _ => new[] { newer, invalid });
            await Fails("wrongAccount", () => mail.RelatedMessages(key, profile, other));
        }
        await Canceled(mail.RelatedMessages(key, profile, other, new CancellationToken(true)));

        script.On("contactContext", _ => profile with { FollowUps = null });
        That(await mail.ContactContext(key) is { FollowUps: null }, "Older responses omit reminders");
        script.On("contactContext", _ => profile with { FollowUps = [] });
        That(await mail.ContactContext(key) is { FollowUps.Length: 0 }, "No active reminders is distinct from an omitted list");

        foreach (var invalid in new[]
        {
            profile with { Email = "sam@example.org,other@example.org" },
            profile with { Recent = [other with { ThreadId = key.ThreadId }] },
            profile with { Recent = [other, other] }
        })
        {
            script.On("contactContext", _ => invalid);
            await Fails("internal", () => mail.ContactContext(key));
        }

        var entered = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        using var release = new ManualResetEventSlim();
        script.On("contactContext", _ => { entered.SetResult(); release.Wait(); return profile; });
        using var selection = new CancellationTokenSource();
        var stale = mail.ContactContext(key, selection.Token);
        try
        {
            await entered.Task.WaitAsync(TimeSpan.FromSeconds(5));
            selection.Cancel();
        }
        finally { release.Set(); }
        await Canceled(stale);

        var started = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        using var finish = new ManualResetEventSlim();
        script.On("contactContext", _ => { started.SetResult(); finish.Wait(); return profile; });
        var pending = mail.ContactContext(key);
        ContactSpeaker? current;
        try
        {
            await started.Task.WaitAsync(TimeSpan.FromSeconds(5));
            current = ContactSpeaker.From(owner, listed, [replacement]);
        }
        finally { finish.Set(); }
        That(await pending is { } delayed && current?.Matches(delayed) == false,
            "A late contact result is stale even when the thread key and row are unchanged and cancellation lost the race");
    }

    private static async Task ContactRefresh(bool inline)
    {
        var reads = new QuerySlot();
        var first = reads.Start();
        async Task Load(CancellationTokenSource source)
        {
            try
            {
                if (inline)
                {
                    // A pending read can finish synchronously in Cancel.
                    var stopped = new TaskCompletionSource();
                    using var registration = source.Token.Register(() => stopped.TrySetResult());
                    await stopped.Task;
                }
                else await Task.Delay(Timeout.Infinite, source.Token);
            }
            catch (OperationCanceledException) when (source.IsCancellationRequested) { }
            finally { reads.Finish(source); }
        }
        var previous = Load(first);
        var here = true;
        var click = reads.WaitForIdle(() => here);
        var replacement = reads.Start();
        var replaced = Load(replacement);
        await previous;
        await Dispatcher.Settle();
        That(!click.IsCompleted, "A second refresh cannot confirm the contact while cancelling the first");
        here = false;
        reads.Cancel();
        here = true;
        var last = reads.Start();
        await replaced;
        That(!click.IsCompleted, "A replaced row cannot lose the click during the dispatcher turn");
        await Dispatcher.Settle();
        That(!click.IsCompleted, "The click waits for the new row to confirm its address");
        reads.Finish(last);
        That(await click, "An unchanged contact can open after the final refresh");
        var another = reads.Start();
        var left = reads.WaitForIdle(() => here);
        here = false;
        reads.Cancel();
        reads.Finish(another);
        That(!await left, "Leaving the contact tab cancels the pending action");
    }
}
