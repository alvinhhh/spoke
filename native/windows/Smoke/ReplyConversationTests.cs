using System.Text.Json;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

// The conversation behind a reply, which can be read even if the original message is unknown.
internal static class ReplyConversationTests
{
    private const long Start = 1_800_000_000;
    private static readonly ThreadKey Key = new("w", "t");
    private static Message Stored(string id, long at) =>
        new("w", id, "t", id, "", [], "kim@client.example", "Kim", ["sam@work.example"], [], "", "Quote", "Can you confirm?", at, false, false,
            "inbox", [], [], "r1");

    internal static async Task Pages()
    {
        var asked = new List<string>();
        // The last two came in the same second. The second one sorts after the first in UTF-16, but before it in UTF-8.
        Message newest = Stored("m9", Start + 5), high = Stored("\U0001F600", Start), low = Stored("\uFF5E", Start), oldest = Stored("a", Start - 5);
        await using var mail = new Mail(new Script().On("replyConversation", r =>
        {
            asked.Add(r.GetRawText());
            return r.TryGetProperty("messageId", out _) ? new ConversationPage([low, oldest], false) : new ConversationPage([newest, high], true);
        }));
        var first = await mail.ReplyConversation(Key, "d1");
        That(first.More && first.Messages.Select(m => m.Id).SequenceEqual([newest.Id, high.Id]), "The newest messages come first");
        That(asked is ["""{"op":"replyConversation","accountId":"w","threadId":"t","draftId":"d1"}"""], "The first page names no message");
        var second = await mail.ReplyConversation(Key, "d1", first.Messages[^1]);
        That(!second.More && second.Messages.Select(m => m.Id).SequenceEqual([low.Id, oldest.Id]), "IDs of the same second follow their UTF-8 order");
        using var request = JsonDocument.Parse(asked[1]);
        That(request.RootElement.GetProperty("messageId").GetString() == high.Id, "The next page follows the last message");

        await Fails("wrongAccount", () => mail.ReplyConversation(Key, "d1", newest with { AccountId = "h" }));
        await Fails("wrongAccount", () => mail.ReplyConversation(Key, "d1", newest with { ThreadId = "other" }));
        That(asked.Count == 2, "A message of another conversation is never sent as the place to go on");
    }

    internal static async Task Refused()
    {
        Func<object> answer = () => throw new MailException("unavailable");
        await using var mail = new Mail(new Script().On("replyConversation", _ => answer()));
        Message newer = Stored("m9", Start + 5), message = Stored("m1", Start);
        Task First() => mail.ReplyConversation(Key, "d1");
        Task Next() => mail.ReplyConversation(Key, "d1", newer);

        await Fails("conversationGone", First);
        await Fails("conversationChanged", Next);
        answer = () => throw new MailException("conflict");
        await Fails("conversationChanged", First);
        await Fails("conversationChanged", Next);
        answer = () => throw new MailException("storage");
        await Fails("storage", First);

        foreach (var foreign in new[] { message with { AccountId = "h" }, message with { ThreadId = "other" }, message with { Id = "" } })
        {
            answer = () => new ConversationPage([newer, foreign], false);
            await Fails("wrongAccount", First);
        }
        Message[][] broken =
        [
            [], [.. Enumerable.Range(0, 9).Select(i => Stored("m" + i, Start - i))], [message with { Folder = "drafts" }],
            [message, newer], [message, message], [message, Stored("m2", Start)],
            [message, message with { At = Start - 1 }], [message with { Id = "  " }],
            [message with { Bcc = ["hidden@example.com"] }],
            [message with { Attachments = [new("note.txt", "text/plain", "YQ==")] }]
        ];
        foreach (var messages in broken)
        {
            answer = () => new ConversationPage(messages, false);
            await Fails("conversationChanged", First);
        }
        answer = () => new ConversationPage([newer], false);
        await First();
        await Fails("conversationChanged", Next);
        // A changed timestamp must not let the boundary message appear twice.
        answer = () => new ConversationPage([message, newer with { At = Start - 1 }], false);
        await Fails("conversationChanged", Next);
        answer = () => new ConversationPage([.. Enumerable.Range(0, 8).Select(i => Stored("m" + i, Start - i))], false);
        await First();
        // The same call works again after a failure.
        await Next();

        foreach (var incomplete in new object[] { new { messages = new[] { message } }, new { more = false } })
        {
            answer = () => incomplete;
            bool refused = false;
            try { await First(); }
            catch (JsonException) { refused = true; }
            That(refused, "A missing part is not taken for the end of the conversation");
        }

        string[] codes = ["originalGone", "originalChanged", "conversationGone", "conversationChanged", "internal"];
        That(codes.Select(c => new MailException(c).Message).Distinct().Count() == codes.Length, "Each code has its own message");
    }

    internal static async Task Stopped()
    {
        int asked = 0;
        using var source = new CancellationTokenSource();
        await using var mail = new Mail(new Script().On("replyConversation", _ =>
        {
            asked++;
            // The dialog closes while the engine is reading.
            source.Cancel();
            return new ConversationPage([Stored("m1", Start)], false);
        }));
        await Canceled(mail.ReplyConversation(Key, "d1", ct: source.Token));
        That(asked == 1, "The late answer is dropped");
        await Canceled(mail.ReplyConversation(Key, "d1", ct: source.Token));
        That(asked == 1, "A closed dialog asks for nothing more");
        That((await mail.ReplyConversation(Key, "d1")).Messages is [{ Id: "m1" }], "Opening it again starts over");
    }

    internal static async Task Native()
    {
        await using var store = await Store.Sample();
        var key = new ThreadKey("work", "quote");
        var draft = await store.Mail.BeginReply(key.AccountId, ComposeMode.Reply, key.ThreadId);
        var saved = await store.Mail.Save(draft.Draft with { Revision = 1, Body = "Saved text" });
        var stored = (await store.Mail.Thread(key)).Where(m => m.Folder != "drafts").ToDictionary(m => m.Id);
        store.Engine.Clear();

        var read = new List<Message>();
        ConversationPage page;
        do
        {
            page = await store.Mail.ReplyConversation(key, saved.Id, read.LastOrDefault());
            read.AddRange(page.Messages);
        }
        while (page.More);
        That(read.Count == stored.Count && read.All(m => stored.ContainsKey(m.Id)), "Every stored message comes once");
        foreach (var message in read)
        {
            var same = stored[message.Id];
            That(message.Body == same.Body && message.Attachments.Length == same.Attachments.Length && message.Attachments.All(a => a.Data == "") &&
                Enumerable.Range(0, message.Attachments.Length).All(i => message.FileAt(i) == same.FileAt(i)),
                "Messages have file references but no file contents");
        }
        await Fails("conversationChanged", () => store.Mail.ReplyConversation(key, saved.Id, read[0] with { Id = "missing" }));
        That(store.Engine.Calls.All(c => c.Op == "replyConversation"), "Reviewing only reads");
        var after = await store.Mail.OpenDraft(saved.AccountId, saved.Id);
        That(after.Revision == saved.Revision && after.Body == saved.Body && after.Attachments.Length == 0, "The reply stays as it was");
    }
}
