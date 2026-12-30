using System.Globalization;
using System.Text.RegularExpressions;

namespace Spoke;

// The visible form of a query. Filters stay ordinary search text, so they can be read, edited, saved and shared between views.
public sealed partial record SearchFilters(string From = "", string To = "", string Subject = "", string Words = "",
    DateOnly? After = null, DateOnly? Before = null, bool Attachment = false, bool Unread = false, bool Starred = false, bool Related = false)
{
    // Terms split as in the engine: a quote may open anywhere in a term, and an unclosed one runs to the end.
    [GeneratedRegex("""(?:"[^"]*(?:"|\z)|[^\s"])+""")]
    private static partial Regex Token();

    private static bool IsRelated(string token) => token.Equals("is:related", StringComparison.OrdinalIgnoreCase);

    // Keep quoted phrases, partially typed fields and spacing intact.
    public static string ToggleRelated(string query) =>
        WithoutFlags(query, onlyRelated: true) ?? "is:related " + query;

    public static string? WithoutFlags(string query, bool onlyRelated = false)
    {
        int start = 0;
        var result = new System.Text.StringBuilder();
        foreach (Match token in Token().Matches(query))
        {
            string term = token.Value.Replace("\"", "");
            int colon = term.IndexOf(':');
            if (!IsRelated(token.Value) && (onlyRelated || colon < 0 || term[..colon].ToLowerInvariant() + term[colon..] is not
                ("is:unread" or "is:starred" or "has:attachment" or "has:attachments"))) continue;
            result.Append(query, start, token.Index - start);
            start = token.Index + token.Length;
            if (start < query.Length) start++;
        }
        if (start == 0) return null;
        return result.Append(query.AsSpan(start)).ToString().Trim();
    }

    // A term moves into the form only if ToQuery writes back the same meaning. Everything else stays in Words exactly as typed.
    public static SearchFilters Parse(string query)
    {
        var filters = new SearchFilters();
        var words = new List<string>();
        foreach (Match token in Token().Matches(query))
        {
            var term = token.Value.Replace("\"", "");
            int colon = term.IndexOf(':');
            var value = term[(colon + 1)..];
            bool text = value.Length > 0 && value == value.Trim();
            var next = (colon < 0 ? "" : term[..colon].ToLowerInvariant()) switch
            {
                "from" or "sender" when text && filters.From == "" => filters with { From = value },
                "to" or "recipient" when text && filters.To == "" => filters with { To = value },
                "subject" when text && filters.Subject == "" => filters with { Subject = value },
                "after" or "since" when Day(value) is DateOnly day => filters.Between(day, null),
                "before" when Day(value) is DateOnly day => filters.Between(null, day),
                "date" when Day(value) is DateOnly day && day < DateOnly.MaxValue => filters.Between(day, day.AddDays(1)),
                "has" when value is "attachment" or "attachments" => filters with { Attachment = true },
                "is" when IsRelated(token.Value) => filters with { Related = true },
                "is" when value == "unread" => filters with { Unread = true },
                "is" when value == "starred" => filters with { Starred = true },
                _ => null
            };
            if (next == null) words.Add(token.Value);
            else filters = next;
        }
        return filters with { Words = string.Join(' ', words) };
    }

    // Date pickers cover a limited range. Dates outside it move to Words instead of changing to the nearest available day.
    // They go first because Words may end in an unclosed quote.
    public SearchFilters WithDatesIn(DateOnly first, DateOnly last)
    {
        bool Outside(DateOnly? day) => day < first || day > last;
        var moved = new SearchFilters(After: Outside(After) ? After : null, Before: Outside(Before) ? Before : null, Words: Words);
        return this with { After = Outside(After) ? null : After, Before = Outside(Before) ? null : Before, Words = moved.ToQuery() };
    }

    // The engine requires every date in a query, so repeated dates only narrow the range.
    private SearchFilters Between(DateOnly? after, DateOnly? before) => this with
    {
        After = After > after ? After : after ?? After,
        Before = Before < before ? Before : before ?? Before
    };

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
            Related ? "is:related" : null,
            Attachment ? "has:attachment" : null, Unread ? "is:unread" : null, Starred ? "is:starred" : null,
            Words.Trim() is { Length: > 0 } words ? words : null
        }.OfType<string>());
    }
}
