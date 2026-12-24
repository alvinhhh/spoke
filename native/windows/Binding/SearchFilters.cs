using System.Globalization;
using System.Text.RegularExpressions;

namespace Spoke;

// The visible form of a query. Filters stay ordinary search text, so they can be read, edited, saved and shared between views.
public sealed partial record SearchFilters(string From = "", string To = "", string Subject = "", string Words = "",
    DateOnly? After = null, DateOnly? Before = null, bool Attachment = false, bool Unread = false, bool Starred = false)
{
    [GeneratedRegex("""(?:(?<name>[A-Za-z]+):)?(?<value>"[^"]*"?|\S+)""")]
    private static partial Regex Token();

    public static SearchFilters Parse(string query)
    {
        var filters = new SearchFilters();
        var words = new List<string>();
        foreach (Match token in Token().Matches(query))
        {
            var value = token.Groups["value"].Value.Trim('"');
            var next = token.Groups["name"].Value.ToLowerInvariant() switch
            {
                "from" when filters.From == "" => filters with { From = value },
                "to" when filters.To == "" => filters with { To = value },
                "subject" when filters.Subject == "" => filters with { Subject = value },
                "after" when Day(value) is DateOnly day => filters with { After = day },
                "before" when Day(value) is DateOnly day => filters with { Before = day },
                "has" when value == "attachment" => filters with { Attachment = true },
                "is" when value == "unread" => filters with { Unread = true },
                "is" when value == "starred" => filters with { Starred = true },
                _ => null
            };
            if (next == null) words.Add(token.Value);
            else filters = next;
        }
        return filters with { Words = string.Join(' ', words) };
    }

    private static DateOnly? Day(string value) =>
        DateOnly.TryParseExact(value, "yyyy-MM-dd", CultureInfo.InvariantCulture, DateTimeStyles.None, out var day) ? day : null;

    public string ToQuery()
    {
        // The engine has no escape for a quote inside a quoted value.
        static string? Term(string name, string value) =>
            value.Replace('"', ' ').Trim() is { Length: > 0 } text ? $"{name}:\"{text}\"" : null;
        static string? Date(string name, DateOnly? day) =>
            day is DateOnly value ? $"{name}:{value.ToString("yyyy-MM-dd", CultureInfo.InvariantCulture)}" : null;
        return string.Join(' ', new[]
        {
            Term("from", From), Term("to", To), Term("subject", Subject), Date("after", After), Date("before", Before),
            Attachment ? "has:attachment" : null, Unread ? "is:unread" : null, Starred ? "is:starred" : null,
            Words.Trim() is { Length: > 0 } words ? words : null
        }.OfType<string>());
    }
}
