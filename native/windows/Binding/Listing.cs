using System.Collections.ObjectModel;
using System.Collections.Specialized;
using System.ComponentModel;
using System.Globalization;
using System.Text;

namespace Spoke;

// Headings and times for a list sorted by date, in the regional format of the device.
public static class Timeline
{
    // Some regional calendars cover only part of the DateTime range.
    public static DateTime? Local(long seconds, CultureInfo culture)
    {
        if (seconds is < -62_135_596_800 or > 253_402_300_799) return null;
        var at = DateTimeOffset.FromUnixTimeSeconds(seconds).LocalDateTime;
        var calendar = culture.DateTimeFormat.Calendar;
        return at >= calendar.MinSupportedDateTime && at <= calendar.MaxSupportedDateTime ? at : null;
    }

    // Use local calendar days, including weeks containing a clock change.
    public static IEnumerable<(string Title, DateTime At)> SendTimes(DateTime now)
    {
        if (now.Hour < 16) yield return ("This evening", now.Date.AddHours(18));
        yield return ("Tomorrow", now.Date.AddDays(1).AddHours(8));
        yield return ("In a week", now.Date.AddDays(7).AddHours(8));
    }

    public static IEnumerable<(string Title, DateTime At, long Seconds)> SendChoices(
        DateTime now, DateTime? scheduled, long after, TimeZoneInfo zone)
    {
        // Use the queued minute, even if the picker has moved an overdue date up to today.
        if (scheduled is DateTime due)
        {
            var any = false;
            var minute = due.AddTicks(-(due.Ticks % TimeSpan.TicksPerMinute));
            foreach (var (title, delay) in new[] { ("+1 hour", TimeSpan.FromHours(1)), ("+1 day", TimeSpan.FromDays(1)) })
            {
                if (minute > DateTime.MaxValue - delay) continue;
                var at = minute + delay;
                if (FutureTime(at, at.TimeOfDay, after, zone) is not long seconds) continue;
                any = true;
                yield return (title, at, seconds);
            }
            if (any) yield break;
        }
        foreach (var (title, at) in SendTimes(now))
            if (FutureTime(at, at.TimeOfDay, after, zone) is long seconds)
                yield return (title, at, seconds);
    }

    public static long? FutureTime(DateTime day, TimeSpan time, long after, TimeZoneInfo zone)
    {
        if (time < TimeSpan.Zero || time >= TimeSpan.FromDays(1)) return null;
        var local = DateTime.SpecifyKind(day.Date.Add(time), DateTimeKind.Unspecified);
        if (zone.IsInvalidTime(local) || zone.IsAmbiguousTime(local)) return null;
        var at = new DateTimeOffset(local, zone.GetUtcOffset(local)).ToUnixTimeSeconds();
        return at > after ? at : null;
    }

    // Grouping solely by date would put a recent related result above an older literal hit.
    public static string MailHeading(DateTime? at, DateTime today, CultureInfo culture, bool related)
    {
        var heading = at is DateTime date ? Heading(date, today, culture) : "Unknown date";
        return related ? "Related · " + heading : heading;
    }

    public static string Heading(DateTime at, DateTime today, CultureInfo culture)
    {
        int days = Age(at, today);
        if (days <= 0) return "Today";
        if (days == 1) return "Yesterday";
        if (days < 7) return Capital(culture.DateTimeFormat.GetDayName(at.DayOfWeek), culture);
        if (at.Year == today.Year && at.Month == today.Month) return "Earlier this month";
        return Capital(at.ToString(at.Year == today.Year ? "MMMM" : "y", culture), culture);
    }

    // In the past week the heading names the day, so the row needs only the time.
    public static string Time(DateTime at, DateTime today, CultureInfo culture) => at.ToString(
        Age(at, today) < 7 ? "t" : at.Year == today.Year ? culture.DateTimeFormat.MonthDayPattern.Replace("MMMM", "MMM") : "d", culture);

    private static int Age(DateTime at, DateTime today) => (today.Date - at.Date).Days;
    private static string Capital(string name, CultureInfo culture) =>
        name.Length == 0 ? name : char.ToUpper(name[0], culture) + name[1..];
}

// What tells one draft from another in the list, such as two replies to the same message.
public sealed record DraftLine(string Heading, string Time, string Edited, string Detail)
{
    public override string ToString() => "DraftLine(<redacted>)";

    private static string? Copies(DraftRow row) => (row.HasCc, row.HasBcc) switch
    {
        (true, true) => "Cc and Bcc", (true, _) => "Cc", (_, true) => "Bcc", _ => null
    };

    public static string Recipient(DraftRow row)
    {
        if (!string.IsNullOrWhiteSpace(row.To)) return "To " + row.To.ReplaceLineEndings(" ").Trim();
        return Copies(row) is { } copies ? copies + " only" : "No recipient";
    }

    // A reader can land on the Cc button without hearing the rest of the row.
    public static string CcContext(DraftRow row, string? mailbox, string edited) =>
        string.Join(" · ", new[]
        {
            string.IsNullOrWhiteSpace(mailbox) ? "" : "From " + Excerpt(mailbox, 320),
            Excerpt(Recipient(row)), Excerpt(row.Subject) is { Length: > 0 } subject ? subject : "No subject", edited
        }.Where(part => part.Length > 0));

    // A note says what is wrong with the draft. Its row then stands under another heading, so the time must do without the day.
    public static DraftLine Of(DraftRow row, string note, DateTime today, CultureInfo culture)
    {
        var copies = !string.IsNullOrWhiteSpace(row.To) && Copies(row) is { } fields ? "Includes " + fields : "";
        var detail = string.Join(" · ", new[] { note, copies, Excerpt(row.Preview) }.Where(s => s.Length > 0));
        if (At(row.Updated, today) is not DateTime at) return new("Date unknown", "", "Edit time unknown", detail);
        var clock = at.ToString("t", culture);
        var time = at.Date == today.Date ? clock : note != "" ? at.ToString("g", culture) : Timeline.Time(at, today, culture);
        // An older row has only a date, which two drafts can share.
        if (note == "" && (today.Date - at.Date).Days >= 7) time += ", " + clock;
        return new(Timeline.Heading(at, today, culture), time, "Edited " + at.ToString("g", culture), detail);
    }

    // Null for a time that was never set, lies in the future or fits no calendar. A day of slack allows for a clock that runs ahead.
    private static DateTime? At(long seconds, DateTime today)
    {
        if (seconds is <= 0 or > 253_402_300_799) return null;
        var at = DateTimeOffset.FromUnixTimeSeconds(seconds).LocalDateTime;
        return at.Date <= today.Date.AddDays(1) ? at : null;
    }

    // One line, limited to 160 characters for body excerpts. Invisible characters could reorder or hide the text around them, except for the
    // two joiners that emoji and some scripts need.
    internal static string Excerpt(string? text, int limit = 160)
    {
        var line = new StringBuilder();
        bool gap = false;
        foreach (var rune in (text ?? "").EnumerateRunes().Take(limit))
        {
            if (Rune.IsWhiteSpace(rune) || Rune.IsControl(rune)) gap = line.Length > 0;
            else if (Rune.GetUnicodeCategory(rune) != UnicodeCategory.Format || rune.Value is 0x200C or 0x200D)
            {
                if (gap) line.Append(' ');
                gap = false;
                line.Append(rune.ToString());
            }
        }
        return line.ToString();
    }
}

public static class Mailboxes
{
    // An account can disappear while its settings dialog is open.
    public static bool SameMailbox(Account a, Account b) =>
        a.Id == b.Id && a.Email == b.Email && a.Provider == b.Provider && a.Sample == b.Sample;

    public static Account[]? WithSignature(Account[] accounts, Account original, Account saved)
    {
        if (!SameMailbox(original, saved)) throw new MailException("wrongAccount");
        var index = Array.FindIndex(accounts, a => SameMailbox(a, original));
        if (index < 0) return null;
        var next = (Account[])accounts.Clone();
        next[index] = next[index] with { Signature = saved.Signature };
        return next;
    }

    // A signature save or a second connection change can supersede a pending read.
    public static async Task<Account[]?> ReadCurrent(Func<Account[]?> current, Func<Task<Account[]>> read)
    {
        while (current() is { } before)
        {
            var updated = await read();
            if (before == current()) return updated;
        }
        return null;
    }

    public static string? PickerProvider(Account account)
    {
        if (account.Sample) return null;
        var domain = account.Email[(account.Email.LastIndexOf('@') + 1)..].ToLowerInvariant();
        return account.Kind switch
        {
            Provider.Gmail when domain is not ("gmail.com" or "googlemail.com") => "Gmail",
            Provider.Graph when domain is not ("outlook.com" or "outlook.co.uk" or "outlook.de" or "outlook.fr" or "outlook.jp"
                or "hotmail.com" or "hotmail.co.uk" or "hotmail.fr" or "hotmail.co.jp"
                or "live.com" or "live.co.uk" or "live.jp" or "msn.com") => "Outlook",
            _ => null
        };
    }

    // The shortest part of the addresses that tells the mailboxes apart, by account ID.
    public static Dictionary<string, string> Labels(Account[] accounts)
    {
        if (accounts.All(a => a.Sample && a.Id is "work" or "personal"))
            return accounts.ToDictionary(a => a.Id, a => a.Id == "work" ? "Work" : "Personal");
        static string Domain(string email) => email[(email.LastIndexOf('@') + 1)..];
        foreach (var part in new Func<string, string>[] { e => Domain(e).Split('.')[0], Domain, e => e[..Math.Max(0, e.LastIndexOf('@'))] })
            if (accounts.Select(a => part(a.Email)).Distinct(StringComparer.OrdinalIgnoreCase).Count() == accounts.Length)
                return accounts.ToDictionary(a => a.Id, a => part(a.Email));
        return accounts.ToDictionary(a => a.Id, a => a.Email);
    }

    // Keep both ends of a long name. If two mailboxes would then look
    // identical, show the part where they differ. Never cut a text element.
    public static Dictionary<string, string> CompactLabels(IReadOnlyDictionary<string, string> labels)
    {
        static string Shorten(string value)
        {
            var starts = StringInfo.ParseCombiningCharacters(value);
            return starts.Length <= 12 ? value : value[..starts[6]] + "…" + value[starts[^5]..];
        }
        var result = labels.ToDictionary(p => p.Key, p => Shorten(p.Value));
        var comparer = StringComparer.OrdinalIgnoreCase;
        foreach (var group in result.GroupBy(p => p.Value, comparer).Where(g => g.Count() > 1).ToArray())
        {
            // Prefer the entire distinguishing word (e.g. accounts or
            // billing), rather than one different letter at the very end.
            var names = group.Select(p => (p.Key, Name: new StringInfo(labels[p.Key]))).ToArray();
            int shortest = names.Min(p => p.Name.LengthInTextElements);
            bool Same(int offset, bool tail) => names.Select(p => p.Name.SubstringByTextElements(
                tail ? p.Name.LengthInTextElements - offset - 1 : offset, 1)).Distinct(comparer).Count() == 1;
            int prefix = 0, suffix = 0;
            while (prefix < shortest && Same(prefix, false)) prefix++;
            while (suffix < shortest - prefix && Same(suffix, true)) suffix++;
            string Middle(StringInfo name)
            {
                int length = name.LengthInTextElements - prefix - suffix;
                if (length <= 0) return Shorten(name.String);
                int start = length <= 10 ? prefix : Math.Max(0, prefix - 3);
                int width = Math.Min(10, length);
                return (start > 0 ? "…" : "") + name.SubstringByTextElements(start, width) +
                    (start + width < name.LengthInTextElements ? "…" : "");
            }
            foreach (var (id, name) in names) result[id] = Middle(name);
        }
        return result.Values.Distinct(comparer).Count() == result.Count ? result : new(labels);
    }

    // The whole address when it fits, otherwise as much of both ends as possible. The cut moves
    // off center, or drops the end, if another mailbox would look the same.
    public static string FitAddress(string address, IEnumerable<string> mailboxes, Func<string, bool> fits)
    {
        if (fits(address)) return address;
        var starts = StringInfo.ParseCombiningCharacters(address);
        var others = mailboxes.Where(other => !other.Equals(address, StringComparison.OrdinalIgnoreCase))
            .Select(other => (Text: other, Starts: StringInfo.ParseCombiningCharacters(other))).ToArray();
        static string Cut(string text, int[] starts, int head, int tail) => head + tail >= starts.Length ? text
            : text[..starts[head]] + "…" + (tail == 0 ? "" : text[starts[^tail]..]);
        string Even(int kept) => Cut(address, starts, (kept + 1) / 2, kept / 2);

        int widest = 0;
        for (int low = 2, high = starts.Length - 1; low <= high;)
        {
            int kept = (low + high) / 2;
            if (fits(Even(kept))) (widest, low) = (kept, kept + 1);
            else high = kept - 1;
        }
        // Not even one character of each end fits, so leave the trimming to the control.
        if (widest == 0) return address;
        for (int kept = widest; kept >= 2; kept--)
            foreach (int head in Enumerable.Range(1, kept).OrderBy(n => Math.Abs(2 * n - kept)).ThenByDescending(n => n))
            {
                string text = Cut(address, starts, head, kept - head);
                if (others.All(other => !Cut(other.Text, other.Starts, head, kept - head).Equals(text, StringComparison.OrdinalIgnoreCase))
                    && fits(text)) return text;
            }
        return Even(widest);
    }
}

// Publish all headings of the first page together. Once rows are on screen,
// retain the existing groups so a refresh can update just the changed rows.
public sealed class ResultGroups<T> : ObservableCollection<T>
{
    public void Update(IReadOnlyList<T> next, Func<T, string> name)
    {
        if (Count != 0)
        {
            Listing.Update(this, next, name, (_, _) => true);
            return;
        }
        if (next.Count == 0) return;
        if (next.Count == 1) { Add(next[0]); return; }
        CheckReentrancy();
        foreach (var group in next) Items.Add(group);
        OnPropertyChanged(new PropertyChangedEventArgs(nameof(Count)));
        OnPropertyChanged(new PropertyChangedEventArgs("Item[]"));
        OnCollectionChanged(new NotifyCollectionChangedEventArgs(NotifyCollectionChangedAction.Reset));
    }
}

public static class Listing
{
    // Puts back a row that a refresh left out, next to a former neighbor.
    public static void Keep<T, TKey>(List<T> page, IReadOnlyList<T> before, int at, T row, Func<T, TKey> key) where TKey : notnull
    {
        var places = new Dictionary<TKey, int>();
        for (int i = 0; i < page.Count; i++) places.TryAdd(key(page[i]), i);
        if (places.ContainsKey(key(row))) return;
        for (int i = at + 1; i < before.Count; i++)
            if (places.TryGetValue(key(before[i]), out int next)) { page.Insert(next, row); return; }
        for (int i = at - 1; i >= 0; i--)
            if (places.TryGetValue(key(before[i]), out int previous)) { page.Insert(previous + 1, row); return; }
        page.Add(row);
    }

    // Farther away than an adjacent screen, a grouped row can be an
    // offscreen placeholder. Ask the list to realize it before measuring.
    public static bool NearViewport(double top, double height) =>
        height > 0 && top >= -height && top <= height * 2;

    // Keep the same reading position unless a shorter viewport would clip the row.
    public static double VisibleTop(double top, double rowHeight, double viewport) =>
        Math.Clamp(top, 0, Math.Max(0, viewport - rowHeight));

    // The scroll offset that returns a row to its place in the viewport.
    // Null if it is there already, or as close as the ends of the list allow.
    public static double? Offset(double offset, double scrollable, double top, double expected)
    {
        double target = Math.Clamp(offset + top - expected, 0, Math.Max(0, scrollable));
        return Math.Abs(target - offset) < 0.5 ? null : target;
    }

    // Removes, moves in and replaces only what differs, so a list keeps its selection, focus and scroll position.
    // Keys must be unique in next.
    public static void Update<T, TKey>(IList<T> shown, IReadOnlyList<T> next, Func<T, TKey> key, Func<T, T, bool> same) where TKey : notnull
    {
        // Archive and Undo usually leave the whole day intact except for
        // one row. Keep the other containers, including their focus and scroll
        // positions. A changed neighbour still needs full reconciliation.
        int before = shown.Count, after = next.Count;
        bool Unchanged(int i, int j)
        {
            var old = shown[i];
            var current = next[j];
            return key(old).Equals(key(current)) && same(old, current);
        }
        if (Math.Abs(before - after) <= 1)
        {
            int first = 0;
            while (first < Math.Min(before, after) && Unchanged(first, first)) first++;
            if (first == before && first == after) return;
            if (before != after)
            {
                int tail = Math.Min(before, after);
                int i = before - 1, j = after - 1;
                while (tail > first && Unchanged(i--, j--)) tail--;
                if (tail == first)
                {
                    if (before > after) shown.RemoveAt(first);
                    else shown.Insert(first, next[first]);
                    return;
                }
            }
        }

        var keys = next.Select(key).ToHashSet();
        for (int i = shown.Count - 1; i >= 0; i--)
            if (!keys.Contains(key(shown[i]))) shown.RemoveAt(i);
        for (int i = 0; i < next.Count; i++)
        {
            int at = i;
            while (at < shown.Count && !key(shown[at]).Equals(key(next[i]))) at++;
            if (at == shown.Count)
            {
                shown.Insert(i, next[i]);
                continue;
            }
            if (at > i)
            {
                var moved = shown[at];
                shown.RemoveAt(at);
                shown.Insert(i, moved);
            }
            if (!same(shown[i], next[i])) shown[i] = next[i];
        }
    }
}
