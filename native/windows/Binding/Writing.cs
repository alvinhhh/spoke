using System.Text.Json;
using System.Text.Json.Serialization;

namespace Spoke;

public enum Greeting { None, Hi, Hello, Hey }

// How messages of one mailbox begin, to everyone or to one person. The engine keeps nothing else of the messages it learned from.
public sealed record WritingStyle(string AccountId, string? Recipient, Greeting Greeting, bool ParagraphBreak, Greeting[] Examples)
{
    // What those messages began with, the most frequent first.
    [JsonIgnore] public string Learned => string.Join(", ", Examples.GroupBy(g => g).OrderByDescending(g => g.Count())
        .Select(g => $"{g.Count()} " + (g.Key == Greeting.None ? "without a greeting" : g.Key.ToString())));
}

// When replies are prepared. The engine replaces all of this at once.
public sealed record PreparedRules(bool Enabled, bool Paused, int DailyLimit, string[] ExcludedSenders)
{
    // One address or domain per line. A pasted list with commas works as well.
    public static string[] Entries(string text) =>
        [.. text.Split(['\r', '\n', ',', ';'], StringSplitOptions.TrimEntries | StringSplitOptions.RemoveEmptyEntries)
            .Distinct(StringComparer.OrdinalIgnoreCase)];

    // What to point at after the engine has refused the list. The engine alone decides what it takes.
    public string? Unreadable => ExcludedSenders.FirstOrDefault(e => WritingExample.Address(e) == null && !Domain(e));

    private static bool Domain(string entry)
    {
        var name = entry.StartsWith('@') ? entry[1..] : entry;
        return name.Contains('.') &&
            name.Split('.').All(part => part.Length > 0 && part[0] != '-' && part.All(c => char.IsLetterOrDigit(c) || c == '-'));
    }
}

// What one mailbox has turned on and learned. Only suggestions made on this device count as on, whatever else an engine may support.
public sealed record WritingState(bool Local, PreparedRules Rules, int Used, DateTimeOffset Resets, WritingStyle[] Styles);

// A sent message to learn from, with the part of its text that the engine reads.
public sealed record WritingExample(string AccountId, string Id, long At, string To, string? Person, string Subject, string Text)
{
    // As many as the engine takes at a time.
    public const int Most = 50;

    public override string ToString() => nameof(WritingExample);

    // Null for a message that the engine would refuse, or that has no text of its own.
    public static WritingExample? From(Message message, Account account)
    {
        bool own = Address(message.From) is string sender && account.Aliases.Append(account.Email).Contains(sender, StringComparer.OrdinalIgnoreCase);
        bool sent = message.Folder.ToLowerInvariant() is "sent" or "sentitems" || message.Labels.Contains("SENT");
        var text = Written(message.Body, account.Signature);
        if (message.AccountId != account.Id || !own || !sent || text.Length == 0) return null;
        var person = message is { To: [var to], Cc: [] } ? Address(to) : null;
        return new(account.Id, message.Id, message.At, string.Join(", ", message.To), person == null ? null : Lower(person), message.Subject, text);
    }

    // The one person that all of these went to, if there is one.
    public static string? Together(IEnumerable<WritingExample> chosen) =>
        chosen.Select(e => e.Person).Distinct().ToArray() is [string person] ? person : null;

    // The engine compares addresses without regard to case for ASCII letters only.
    private static string Lower(string address) => string.Concat(address.Select(c => char.IsAsciiLetterUpper(c) ? char.ToLowerInvariant(c) : c));

    // One address, with or without a name in front of it. Never a guess at which one of a list was meant.
    internal static string? Address(string text)
    {
        var address = text.Trim();
        if (address.AsSpan().ContainsAny(",;\r\n")) return null;
        int open = address.IndexOf('<');
        if (open >= 0)
        {
            if (address.AsSpan(0, open).ContainsAny('@', '>') || !address.EndsWith('>')) return null;
            address = address[(open + 1)..^1].Trim();
        }
        int at = address.IndexOf('@');
        return at > 0 && at == address.LastIndexOf('@') && at < address.Length - 1 &&
            !address.Any(c => c is '<' or '>' || char.IsWhiteSpace(c) || char.IsControl(c)) ? address : null;
    }

    // The engine stops in the same places. So the list shows what it reads, and never a signature or somebody else's words.
    private static string Written(string body, string signature)
    {
        var signed = signature.Split('\n', StringSplitOptions.TrimEntries).FirstOrDefault(line => line.Length > 0);
        var lines = body.Split('\n', StringSplitOptions.TrimEntries).TakeWhile(line => line != signed && !Ends(line));
        return string.Join('\n', lines.Where(line => line.Length > 0));
    }

    private static bool Ends(string line)
    {
        bool Starts(string text) => line.StartsWith(text, StringComparison.OrdinalIgnoreCase);
        bool Has(string text) => line.Contains(text, StringComparison.OrdinalIgnoreCase);
        return line is ['>' or '|' or '<', ..] || Starts("--") || Starts("___") || Starts("from:") || Starts("sent from ") || Starts("get outlook") ||
            Has("original message") || Has("forwarded message") || line.EndsWith("wrote:", StringComparison.OrdinalIgnoreCase) ||
            (Starts("on ") && Has(" wrote"));
    }
}

// A reply that waits for review, and its message without the signature.
public sealed record PreparedReply(string Message, Proposal Proposal)
{
    public override string ToString() => nameof(PreparedReply);
}

internal sealed record AssistantSettings(string AccountId, string Route, AssistantUse Predraft);
internal sealed record AssistantUse(bool Enabled, bool Paused, int DailyLimit, string[] ExcludedSenders, int Used, long? Day = null);
internal sealed record PreparedAnswer(string ProposalId, string Message, string[] SourceIds, long ExpiresAt, ModelWarning[]? Warnings = null);

public sealed partial class Mail
{
    public MailboxWriting Writing(Account account) => new(this, account);

    // The writing style and prepared replies of one mailbox. The engine makes both on this device, and only while its local route is on.
    public sealed class MailboxWriting
    {
        private const int Conversations = 20;
        private const long Day = 86_400;
        private readonly Mail mail;
        private readonly Account account;
        internal MailboxWriting(Mail mail, Account account) => (this.mail, this.account) = (mail, account);

        internal TimeProvider Clock { get; init; } = TimeProvider.System;

        // Every answer has to be about this mailbox.
        private void Own(string accountId)
        {
            if (accountId != account.Id) throw new MailException("wrongAccount");
        }

        private async Task<AssistantSettings> Settings(CancellationToken ct)
        {
            var settings = await mail.Call<AssistantSettings>(new { op = "getAI", accountId = account.Id }, ct).ConfigureAwait(false);
            Own(settings.AccountId);
            return settings;
        }

        public async Task<WritingState> State(CancellationToken ct = default)
        {
            var settings = await Settings(ct).ConfigureAwait(false);
            bool local = settings.Route == "local";
            var use = settings.Predraft;
            // The engine counts by the day in UTC.
            long today = Clock.GetUtcNow().ToUnixTimeSeconds() / Day;
            return new(local, new(local && use.Enabled, use.Paused, use.DailyLimit, use.ExcludedSenders), use.Day == today ? use.Used : 0,
                DateTimeOffset.FromUnixTimeSeconds((today + 1) * Day), local ? await Styles(ct).ConfigureAwait(false) : []);
        }

        // The one for everyone comes first.
        private async Task<WritingStyle[]> Styles(CancellationToken ct)
        {
            var answer = await mail.Call<JsonElement>(new { op = "getStyle", accountId = account.Id }, ct).ConfigureAwait(false);
            if (answer.ValueKind == JsonValueKind.Null) return [];
            var styles = Wire.Read<WritingStyle[]>(answer.GetProperty("profiles"));
            foreach (var style in styles) Own(style.AccountId);
            return [.. styles.OrderBy(s => s.Recipient, StringComparer.Ordinal)];
        }

        public Task Configure(PreparedRules rules) => mail.Assist<Unit>(new
        {
            op = "setPredraft", accountId = account.Id, rules.Enabled, rules.Paused, rules.DailyLimit, rules.ExcludedSenders
        }, lane: mail.edits);

        // Leaves the limit and the excluded senders as they are.
        public async Task Pause(bool paused)
        {
            var now = await State().ConfigureAwait(false);
            await Configure(now.Rules with { Paused = paused }).ConfigureAwait(false);
        }

        // Sent messages that can be learned from, newest first within the conversations that were read. Next is where older ones follow.
        public async Task<(WritingExample[] Items, int Next, bool More)> Sent(int offset, CancellationToken ct)
        {
            while (true)
            {
                var page = await mail.List(account.Id, View.Sent, null, Conversations, offset, ct).ConfigureAwait(false);
                var found = new List<WritingExample>();
                foreach (var row in page.Rows)
                {
                    Own(row.AccountId);
                    foreach (var message in await mail.Thread(row.Key, ct).ConfigureAwait(false))
                        if (WritingExample.From(message, account) is WritingExample example) found.Add(example);
                }
                offset += page.Rows.Length;
                bool more = page.More && page.Rows.Length > 0;
                // A page can have nothing to learn from while older ones do.
                if (found.Count > 0 || !more) return ([.. found.OrderByDescending(e => e.At)], offset, more);
            }
        }

        // Consent means that a person chose exactly these messages for this. The result replaces what was learned before for everyone, or for
        // the one person that all of them went to.
        public async Task<WritingStyle> Learn(WritingExample[] chosen, string? person, bool consent)
        {
            if (!consent) throw new MailException("denied");
            if (chosen.Length is 0 or > WritingExample.Most) throw new MailException("invalid");
            foreach (var example in chosen) Own(example.AccountId);
            if (person != null && WritingExample.Together(chosen) != person) throw new MailException("wrongAccount");
            string[] messageIds = [.. chosen.Select(e => e.Id)];
            return await Change(new { op = "style", accountId = account.Id, messageIds, recipient = person, consent }).ConfigureAwait(false);
        }

        // Takes over the greeting and the blank line. The examples stay what was learned.
        public Task<WritingStyle> Edit(WritingStyle style)
        {
            Own(style.AccountId);
            return Change(new { op = "editStyle", accountId = account.Id, profile = style });
        }

        private async Task<WritingStyle> Change(object request)
        {
            var saved = await mail.Assist<WritingStyle>(request, lane: mail.edits).ConfigureAwait(false);
            Own(saved.AccountId);
            return saved;
        }

        // Erases every style of this mailbox, and the suggestions that wait for review, because they may already use one.
        public Task Erase() => mail.Call<Unit>(new { op = "clearStyle", accountId = account.Id }, lane: mail.edits);

        // The reply that is ready for an editor in which nothing is written yet. Null without one. It counts toward the daily limit when it is
        // prepared, not when it is asked for again, so an editor that it cannot fit asks for nothing. This changes and saves no draft.
        // Access from the window dispatcher only.
        public async Task<PreparedReply?> Offer(DraftSession session, CancellationToken ct)
        {
            session.Capture();
            var draft = session.Current;
            Own(draft.AccountId);
            if (draft.ThreadId is not string threadId || !Unwritten(draft)) return null;
            try
            {
                if ((await Settings(ct)).Route != "local") return null;
                var ready = await mail.Assist<PreparedAnswer>(new { op = "predraft", accountId = account.Id, threadId }, ct);
                var thread = await mail.Thread(new(account.Id, threadId), ct);
                foreach (var message in thread) Own(message.AccountId);
                // It was made without a draft. This is the engine's word that it fits this one, and that no newer mail has arrived.
                await mail.Assist<Unit>(new
                {
                    op = "checkSuggestion", accountId = account.Id, ready.ProposalId, draft = draft with { Attachments = [] }
                }, ct);
                session.Capture();
                if (session.Current != draft) return null;
                var text = string.IsNullOrWhiteSpace(draft.Body) ? ready.Message : ready.Message + draft.Body;
                var suggestion = new Suggestion(text, ready.SourceIds, draft.Revision, ready.ProposalId, ready.ExpiresAt, ready.Message, ready.Warnings);
                Review.Sources(suggestion, thread);
                return new(ready.Message, new(draft, suggestion, thread));
            }
            // Off, paused, excluded, used up, already dealt with, or overtaken. The engine does not say which, and writing goes on either way.
            catch (MailException e) when (e.Code is "suggestionsOff" or "unavailable" or "rateLimited" or "conflict") { return null; }
        }

        // As the engine opens a reply: to one address, with nothing above the signature.
        private static bool Unwritten(Draft draft) => draft.Cc.Length + draft.Bcc.Length == 0 && WritingExample.Address(draft.To) != null &&
            (string.IsNullOrWhiteSpace(draft.Body) || draft.Body.StartsWith("\n\n-- \n", StringComparison.Ordinal));
    }
}
