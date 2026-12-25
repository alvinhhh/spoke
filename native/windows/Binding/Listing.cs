using System.Globalization;

namespace Spoke;

// Headings and times for a list sorted by date, in the regional format of the device.
public static class Timeline
{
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

public static class Mailboxes
{
    // The shortest part of the addresses that tells the mailboxes apart, by account ID.
    public static Dictionary<string, string> Labels(Account[] accounts)
    {
        static string Domain(string email) => email[(email.LastIndexOf('@') + 1)..];
        foreach (var part in new Func<string, string>[] { e => Domain(e).Split('.')[0], Domain, e => e[..Math.Max(0, e.LastIndexOf('@'))] })
            if (accounts.Select(a => part(a.Email)).Distinct(StringComparer.OrdinalIgnoreCase).Count() == accounts.Length)
                return accounts.ToDictionary(a => a.Id, a => part(a.Email));
        return accounts.ToDictionary(a => a.Id, a => a.Email);
    }
}

public static class Listing
{
    // Removes, moves in and replaces only what differs, so a list keeps its selection, focus and scroll position.
    // Keys must be unique in next.
    public static void Update<T, TKey>(IList<T> shown, IReadOnlyList<T> next, Func<T, TKey> key, Func<T, T, bool> same) where TKey : notnull
    {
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
