using System.Text.Json.Serialization;

namespace Spoke;

// What outgoing mail of one mailbox, or one of its drafts, asks for. Without an origin there is no image service.
// Spoke never sets one by itself. The “Sent with Spoke” link is separate and on unless somebody turned it off.
public sealed record TrackingSettings(string AccountId, bool Sample,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.Never)] string? Origin, bool Pixel, bool Receipt,
    bool SpokeFooter = true)
{
    // The service Spoke runs. Some builds offer it as a shortcut in Settings.
    public const string SpokeService = "https://spoke-open.alvinhua.ng";

    // What the confirmation says about the service it names.
    public string ServiceDisclosure() =>
        "When you send a tracked image, Spoke registers it here. The service sees the time and IP address of registration and each load. " +
        (Origin == SpokeService
            ? "It gets an image ID, request times and a broad client category, such as phone or image proxy. " +
                "New links and these records last up to 365 days. Cloudflare recovery copies can last up to 7 more. "
            : "It can also record a broad client category, such as phone or image proxy. " +
                "Links last up to 14 days. The service decides how long it keeps its records. ") +
        "Spoke doesn’t send the service account details, email addresses, subjects or message text.";

    public string DefaultSummary() => (Pixel, Receipt) switch
    {
        (true, true) => "By default, add a tracked image and ask for a read receipt.",
        (true, false) => "By default, add a tracked image without asking for a read receipt.",
        (false, true) => "By default, ask for a read receipt without adding a tracked image.",
        _ => "Tracked images and read receipt requests are off by default."
    };

    public string FooterSummary() => SpokeFooter ? "“Sent with Spoke” is on by default." : "“Sent with Spoke” is off by default.";

    public TrackingSettings SampleOpens(bool enabled)
    {
        if (!Sample) throw new MailException("denied");
        return this with { Origin = "https://images.example.org", Pixel = enabled };
    }

    // The settings as entered. Without a service there is no image, and the receipt does not depend on either.
    public TrackingSettings Change(string address, bool pixel, bool receipt)
    {
        var origin = string.IsNullOrWhiteSpace(address) ? null : Service(address);
        return this with { Origin = origin, Pixel = pixel && origin != null, Receipt = receipt };
    }

    // The address in the form the engine stores. Only this form is shown for approval. The engine checks the name once more.
    public static string Service(string text) => TryService(text) ?? throw new MailException("trackingAddress");

    internal static string? TryService(string text)
    {
        var typed = text.Trim().ToLowerInvariant();
        if (!typed.Contains("://")) typed = "https://" + typed;
        if (typed.EndsWith('/')) typed = typed[..^1];
        if (typed.EndsWith(":443")) typed = typed[..^4];
        return typed.All(char.IsAscii) && Uri.TryCreate(typed, UriKind.Absolute, out var uri) && uri.Scheme == Uri.UriSchemeHttps &&
            uri.HostNameType == UriHostNameType.Dns && uri.Host.Contains('.') &&
            uri.GetComponents(UriComponents.SchemeAndServer, UriFormat.UriEscaped) == typed
            ? typed : null;
    }
}

// An image choice belongs to one service. Editing the address can clear that choice, never make it.
public sealed class TrackingSelection(TrackingSettings saved, bool offersSpoke = false)
{
    private string custom = "";
    public string? Origin { get; private set; } = saved.Origin;
    public bool Pixel { get; private set; } = saved.Origin != null && saved.Pixel;

    public void EditAddress(string address)
    {
        var origin = TrackingSettings.TryService(address);
        if (origin != Origin) Pixel = false;
        Origin = origin;
    }

    // The button that switches between Spoke's service and another one. Null if this build doesn't offer Spoke's.
    public string? SwitchLabel => !offersSpoke ? null
        : Origin == TrackingSettings.SpokeService ? "Use a custom service" : "Use Spoke’s service";

    // The address to show after somebody pressed that button. A custom address comes back as it was typed. Images stay off until they
    // are chosen for the new address, and nothing is stored before the usual confirmation.
    public string Switch(string address)
    {
        EditAddress(address);
        if (!offersSpoke) return address;
        string next = custom;
        if (Origin != TrackingSettings.SpokeService) (custom, next) = (address, TrackingSettings.SpokeService);
        EditAddress(next);
        return next;
    }

    public void ChooseImage(bool enabled) => Pixel = enabled && Origin != null;

    public TrackingSettings Settings(string address, bool receipt)
    {
        EditAddress(address);
        return saved.Change(address, Pixel, receipt);
    }
}

// One tracked image. A load is a request for it, by a person, a scanner or a mail privacy proxy. No result shows that a message was
// delivered or read, so no text here says that.
public sealed record ImageEvent(string EventId, string Subject, string Origin, long CreatedAt, long ExpiresAt, long? FirstLoadAt, string State)
{
    public string? Recipient { get; init; }
    public int? RecipientCount { get; init; }
    public override string ToString() => nameof(ImageEvent);

    // The one person this copy went to, if the stored text is exactly one plain address. Anything else stays unnamed.
    [JsonIgnore] public string? CopyAddress => RecipientCount is null or 0 or 1 ? PlainAddress(Recipient) : null;
    [JsonIgnore] public string? Audience => RecipientCount > 1 ? $"Shared by {RecipientCount} recipients"
        : CopyAddress is string to ? "To: " + to : null;

    internal bool SameLink(ImageEvent other) => EventId == other.EventId && Origin == other.Origin &&
        RecipientCount == other.RecipientCount && Recipient == other.Recipient;

    // The engine stores an ASCII address without a name here. Older or damaged rows can hold anything.
    internal static string? PlainAddress(string? text) =>
        text != null && WritingExample.Address(text) == text && text.All(char.IsAscii) && !text.AsSpan().ContainsAny("\":()\\") &&
        text.IndexOf('@') <= 64 && text.Split('@', '.').All(part => part.Length > 0) &&
        Uri.CheckHostName(text[(text.IndexOf('@') + 1)..]) == UriHostNameType.Dns ? text : null;

    // For a button that is clear only next to the selected row.
    public string ActionName(string action) =>
        RecipientCount > 1 ? $"{action.TrimEnd('…')} for all {RecipientCount} recipients" :
        CopyAddress is string to ? $"{action.TrimEnd('…')} for the copy to {to}" : action;

    // Tells copies with the same subject apart, also when one person got two of them.
    public string Label(string subject, Func<long, string> time, string separator = " · ") =>
        string.Join(separator, new[] { subject, Audience, Added(time) }.OfType<string>());

    public string Added(Func<long, string> time) => "Added " + time(CreatedAt);

    // The service may still have it and record a load.
    public bool Live(long now) => State is "active" or "reserved" or "removing" && ExpiresAt > now;
    public bool Checkable(long now) => State is "active" or "missing" && ExpiresAt > now;
    // Even an image that was left out or not found may exist at the service. Only a confirmed deletion ends this.
    [JsonIgnore] public bool Revocable => State != "revoked";
    [JsonIgnore] public string StopAction => State == "removing" ? "Retry deletion" : "Stop tracking";

    // A load that was recorded once stays part of the result until the service has deleted the image.
    public string Result(Func<long, string> time)
    {
        var load = FirstLoadAt is long at ? "First image load " + time(at) : State == "active" ? "No image load recorded" : null;
        var state = State switch
        {
            "reserved" => "Image registered, but not confirmed as sent",
            "unavailable" => "Image left out, because the service didn’t confirm it",
            "missing" => "The service can’t find this image",
            "removing" => "Deletion not confirmed. Retry when connected",
            "revoked" => "Deleted at the service",
            _ => null
        };
        return string.Join(". ", new[] { load, state }.OfType<string>()) is { Length: > 0 } text ? text : "No result";
    }
}

public sealed partial class Mail
{
    public MailboxTracking Tracking(Account account) => new(this, account);

    // The origin is always part of a change. Null says that there is no service. The engine refuses a change that doesn't say.
    private sealed record TrackingChange(string Op, string AccountId, string Action, string? DraftId,
        [property: JsonIgnore(Condition = JsonIgnoreCondition.Never)] string? Origin, bool Pixel, bool Receipt,
        bool SpokeFooter, bool? Confirmed);

    // Not in the lane of the edits, so a slow answer never holds up saving the text.
    internal async Task<TrackingSettings> ChooseTracking(string draftId, TrackingSettings chosen)
    {
        var saved = await Call<TrackingSettings>(new TrackingChange("tracking", chosen.AccountId, "choose", draftId, chosen.Origin,
            chosen.Pixel, chosen.Receipt, chosen.SpokeFooter, null)).ConfigureAwait(false);
        return saved == chosen ? saved : throw new MailException(saved.AccountId == chosen.AccountId ? "internal" : "wrongAccount");
    }

    // The settings and images of one mailbox. Only Check and Revoke contact a service.
    public sealed class MailboxTracking
    {
        // As many images as the engine returns at a time.
        private const int Page = 100;
        private readonly Mail mail;
        private readonly Account account;
        internal MailboxTracking(Mail mail, Account account) => (this.mail, this.account) = (mail, account);

        // How long a request waits while mail syncs.
        internal TimeSpan Patience { get; init; } = TimeSpan.FromSeconds(15);

        private TrackingSettings Own(TrackingSettings settings) =>
            settings.AccountId == account.Id && settings.Sample == account.Sample ? settings : throw new MailException("wrongAccount");

        public async Task<TrackingSettings> Status(CancellationToken ct = default) =>
            Own(await mail.TrackingStatus(account.Id, null, ct).ConfigureAwait(false));

        // Also says whether Settings may offer Spoke's own service. The offer stays apart from the settings, so no request can contain it.
        public async Task<(TrackingSettings Settings, bool OffersSpoke)> Options(CancellationToken ct = default)
        {
            var now = await mail.Call<MailboxStatus>(new { op = "tracking", accountId = account.Id, action = "status" }, ct).ConfigureAwait(false);
            return (Own(new(now.AccountId, now.Sample, now.Origin, now.Pixel, now.Receipt, now.SpokeFooter)),
                !account.Sample && now.HostedOrigin == TrackingSettings.SpokeService);
        }

        private sealed record MailboxStatus(string AccountId, bool Sample, string? Origin, bool Pixel, bool Receipt,
            bool SpokeFooter = true, string? HostedOrigin = null);

        // Confirmed means that a person agreed to these settings with the full address of the service in view.
        public async Task<TrackingSettings> Configure(TrackingSettings next, bool confirmed, CancellationToken ct = default)
        {
            if (!confirmed) throw new MailException("denied");
            Own(next);
            TrackingSettings saved;
            try
            {
                saved = await Alone<TrackingSettings>(new TrackingChange("tracking", account.Id, "configure", null, next.Origin, next.Pixel,
                    next.Receipt, next.SpokeFooter, confirmed), ct).ConfigureAwait(false);
            }
            catch (MailException e) when (e.Code == "invalid") { throw new MailException("trackingAddress"); }
            return Own(saved) == next ? saved : throw new MailException("internal");
        }

        // What this device knows, newest first, in whole pages until there are as many as wanted. It always reads from the start, because
        // images are added and expire between two calls. More means that there may be earlier ones.
        public async Task<(ImageEvent[] Items, bool More)> Events(int wanted = 1, CancellationToken ct = default,
            ImageEvent? selection = null)
        {
            ImageEvent[] all = [];
            int extraPages = 0;
            int offset = 0;
            bool more;
            do
            {
                var page = await mail.Call<ImageEvent[]>(new
                {
                    op = "tracking", accountId = account.Id, action = "events", offset = offset == 0 ? (int?)null : offset
                }, ct).ConfigureAwait(false);
                int known = all.Length;
                all = [.. all.Concat(page).DistinctBy(e => e.EventId)];
                offset += page.Length;
                more = page.Length >= Page && all.Length > known;
            }
            // A new image can move the selection across a page boundary. Stop
            // when the newest-first list has passed it, even if it expired.
            while (more && (all.Length < wanted ||
                (selection != null && all[^1].CreatedAt >= selection.CreatedAt &&
                 !all.Any(e => e.EventId == selection.EventId) && extraPages++ < 10)));
            return (all, more);
        }

        public Task<ImageEvent> Check(ImageEvent seen, CancellationToken ct = default) => Ask(seen, "refresh", "imageService", ct);
        public Task<ImageEvent> Revoke(ImageEvent seen, CancellationToken ct = default) => Ask(seen, "revoke", "imageKept", ct);

        // One request to the service that made this image, whichever one the mailbox uses now.
        private async Task<ImageEvent> Ask(ImageEvent seen, string action, string failure, CancellationToken ct)
        {
            if (account.Sample) throw new MailException("imageSample");
            ImageEvent latest;
            try
            {
                latest = await Alone<ImageEvent>(new { op = "tracking", accountId = account.Id, action, seen.EventId, seen.Origin }, ct)
                    .ConfigureAwait(false);
            }
            // The usual words for these codes are about the mailbox.
            catch (MailException e)
            {
                throw new MailException(e.Code switch { "offline" or "invalid" => failure, "unavailable" => "imageGone", _ => e.Code });
            }
            if (!latest.SameLink(seen)) throw new MailException("internal");
            return action != "revoke" || latest.State == "revoked" ? latest : throw new MailException("imageKept");
        }

        // The engine does one of these or a sync at a time for a mailbox, so they share a lane. What it has stored is reported even if
        // the caller gave up meanwhile.
        private async Task<T> Alone<T>(object request, CancellationToken ct)
        {
            using var limit = CancellationTokenSource.CreateLinkedTokenSource(ct);
            limit.CancelAfter(Patience);
            try { return await mail.Call<T>(request, limit.Token, mail.refresh, stored: true).ConfigureAwait(false); }
            catch (OperationCanceledException) when (limit.IsCancellationRequested && !ct.IsCancellationRequested) { throw new MailException("trackingBusy"); }
            catch (MailException e) when (e.Code == "conflict") { throw new MailException("trackingBusy"); }
        }
    }
}

// The tracked images of one mailbox as this device last knew them. After a failed request the earlier result stays and counts as old.
// Access from the window dispatcher only.
public sealed class ImageHistory(Mail.MailboxTracking client)
{
    private readonly HashSet<string> old = [];
    private int changes;

    public ImageEvent[] Items { get; private set; } = [];
    public bool More { get; private set; }
    // An unconfirmed deletion says so itself.
    public bool Old(ImageEvent item) => item.State != "removing" && old.Contains(item.EventId);

    // Where to put the selection back. An image that has left the list leaves nothing selected, never another copy.
    public int Position(ImageEvent? previous) =>
        previous != null ? Array.FindIndex(Items, previous.SameLink) : Items.Length > 0 ? 0 : -1;

    // A check started in a previous dialog can still update or reorder the list.
    public event Action? Changed;
    public ImageEvent? Selected { get; set; }

    // New arrivals go above the rows we displayed. Continue below those rows,
    // unless the sender made a different selection while the page loaded.
    public bool ContinueAfter(ImageEvent? before, ImageEvent? tail)
    {
        if (before == null || Selected == null || !before.SameLink(Selected) || tail == null ||
            Current(before) == null) return false;
        int index = Position(tail);
        if (index < 0 || index + 1 >= Items.Length) return false;
        Selected = Items[index + 1];
        return true;
    }

    // At least as many as before. If that fails, everything stays as it is.
    public Task Load(CancellationToken ct = default) => Read(Items.Length, ct);
    public Task LoadMore(CancellationToken ct = default) => Read(Items.Length + 1, ct);

    private async Task Read(int wanted, CancellationToken ct)
    {
        while (true)
        {
            int before = changes;
            var selection = Selected;
            var (items, more) = await client.Events(Math.Max(wanted, Items.Length), ct, selection);
            // These may be older than what arrived meanwhile. A newly selected
            // row at the bottom might also have just slipped onto another page.
            if (before != changes) continue;
            if (more && Selected is { } now && !now.Equals(selection) &&
                !items.Any(e => e.EventId == now.EventId)) continue;
            (Items, More) = (items, more);
            changes++;
            Changed?.Invoke();
            return;
        }
    }

    public Task<ImageEvent> Check(ImageEvent seen, CancellationToken ct = default) => Update(seen, () => client.Check(seen, ct));
    public Task<ImageEvent> Revoke(ImageEvent seen, CancellationToken ct = default) => Update(seen, () => client.Revoke(seen, ct));

    // A dialog can remain open while another request reloads the history.
    public ImageEvent? Current(ImageEvent seen) => Items.FirstOrDefault(seen.SameLink);

    private async Task<ImageEvent> Update(ImageEvent seen, Func<Task<ImageEvent>> ask)
    {
        if (Current(seen) is not { Revocable: true }) throw new MailException("imageChanged");
        try
        {
            var latest = await ask();
            changes++;
            Items = [.. Items.Select(e => e.SameLink(latest) ? latest : e)];
            old.Remove(latest.EventId);
            Changed?.Invoke();
            return latest;
        }
        catch (MailException)
        {
            changes++;
            old.Add(seen.EventId);
            // The engine may have dropped an expired image, or noted a deletion that the service did not confirm.
            try { await Load(); }
            catch (MailException) { Changed?.Invoke(); }
            throw;
        }
    }
}

// The read receipt, tracked image and “Sent with Spoke” link that one open draft asks for. What was chosen last counts, and until the engine has stored that,
// the draft is neither sent nor closed. The text is saved on its own and never waits for this.
// Access from the window dispatcher only.
public sealed class DraftTracking(Mail mail, string accountId, string draftId)
{
    private string id = draftId;
    private TrackingSettings? stored, chosen;
    private Task work = Task.CompletedTask;

    // Late control events must not change a draft that has been queued or discarded.
    internal bool Locked { get; set; }
    // As chosen, also while that is being stored. Null until the engine has answered once.
    public TrackingSettings? Current => chosen ?? stored;
    public bool Unsaved => chosen != null;
    // Why the last attempt to read or store it failed.
    public MailException? Problem { get; private set; }
    public event Action? Changed;

    public Task Load() => Start();

    // After the settings of the mailbox changed. A draft without a choice of its own follows them.
    public async Task Reload()
    {
        try { await work; }
        catch (MailException) { }
        stored = null;
        await Start();
    }

    // Changes only what is given.
    public Task Choose(bool? pixel = null, bool? receipt = null, bool? footer = null)
    {
        if (Locked) return Task.CompletedTask;
        if (Current is not TrackingSettings now) throw new MailException("trackingUnknown");
        var next = now with { Pixel = pixel ?? now.Pixel, Receipt = receipt ?? now.Receipt, SpokeFooter = footer ?? now.SpokeFooter };
        if (next.Pixel && next.Origin == null) throw new MailException("invalid");
        chosen = next;
        Changed?.Invoke();
        return Flush();
    }

    // The text goes on as another draft, which would start with the mailbox's settings. It keeps what this one asked for.
    internal async void Move(string next)
    {
        id = next;
        chosen ??= stored;
        // A failure stays in Problem, and sending or closing tries again.
        try { await Flush(); }
        catch (Exception e) when (e is MailException or ObjectDisposedException or OperationCanceledException) { }
    }

    // Returns once no choice is left to store. Fails if one cannot be.
    public async Task Flush()
    {
        while (chosen != null) await Start();
    }

    // For the confirmation before sending. Null means that the settings cannot be read, which holds nothing back but has to be said.
    public async Task<TrackingSettings?> Settle()
    {
        try { if (stored == null || !work.IsCompleted) await Start(); }
        catch (MailException) when (stored == null) { }
        await Flush();
        return stored;
    }

    private Task Start() => work.IsCompleted ? work = Run() : work;

    private async Task Run()
    {
        Problem = null;
        try
        {
            if (stored == null) await Read();
            bool replaced = false;
            while (chosen is TrackingSettings next)
            {
                var draft = id;
                try { stored = await mail.ChooseTracking(draft, next); }
                catch (MailException e) when (e.Code == "conflict")
                {
                    var latest = await mail.TrackingStatus(accountId, draft);
                    if (latest.Origin == next.Origin) throw;
                    // More clicks can arrive during either await. Keep the last choice,
                    // but never carry consent for one image service over to another.
                    var current = chosen ?? next;
                    stored = latest;
                    chosen = latest with { Pixel = false, Receipt = current.Receipt, SpokeFooter = current.SpokeFooter };
                    replaced = true;
                    continue;
                }
                if (draft == id && chosen == next) chosen = null;
            }
            if (replaced) throw new MailException("trackingChanged");
        }
        catch (MailException e)
        {
            Problem = e.Code is "storage" or "trackingChanged" ? e : new(stored == null ? "trackingUnknown" : "trackingUnsaved");
            throw Problem;
        }
        finally { Changed?.Invoke(); }
    }

    private async Task Read()
    {
        var draft = id;
        stored = await mail.TrackingStatus(accountId, draft);
        if (draft != id) chosen ??= stored;
    }

    // Around a discard that can be undone. The draft comes back as a new one.
    public static async Task<TrackingSettings?> Read(Mail mail, Draft draft)
    {
        try { return await mail.TrackingStatus(draft.AccountId, draft.Id); }
        catch (MailException) { return null; }
    }
}
