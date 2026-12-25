using System.Text;

namespace Spoke;

// One snippet while it is written. It keeps the text until that is stored, whatever happens to a request or a dialog meanwhile.
public sealed class SnippetEdit(Snippet? original = null)
{
    // The stored snippet that saving replaces. Without one, saving adds a snippet.
    public Snippet? Original { get; internal set; } = original;
    public string Name { get; set; } = original?.Name ?? "";
    public string Text { get; set; } = original?.Text ?? "";
    public bool Changed => Name != (Original?.Name ?? "") || DraftSession.Plain(Text) != (Original?.Text ?? "");

    // Only when asked for, because the snippet then differs from what was pasted.
    public void RemoveHidden() => (Name, Text) = (Visible(Name), Visible(DraftSession.Plain(Text)));

    private static string Visible(string text) => string.Concat(text.EnumerateRunes().Where(c => !Hidden(c)));

    // What the engine never stores: control codes, marks that turn the direction of text, and tag characters.
    private static bool Hidden(Rune c) => (Rune.IsControl(c) && c.Value is not ('\n' or '\t')) ||
        c.Value is (>= 0x202A and <= 0x202E) or (>= 0x2066 and <= 0x2069) or (>= 0xE0000 and <= 0xE007F);

    // The engine refuses without a reason. This finds it in the documented limits, counted in the same characters.
    internal string Problem(int stored)
    {
        static int Length(string text) => text.EnumerateRunes().Count();
        var name = string.Join(' ', Name.Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries));
        if (Length(name) is 0 or > 80) return "snippetName";
        if (string.IsNullOrWhiteSpace(Text) || Length(DraftSession.Plain(Text)) > 10_000) return "snippetText";
        return Original == null && stored >= 100 ? "snippetLimit" : "snippetHidden";
    }
}

// The snippets of one mailbox. Each answer is the whole list, so it never mixes two versions, and nothing from another mailbox
// gets in. Access from the window dispatcher only.
public sealed class SnippetList(Mail mail, string accountId)
{
    private readonly Stack<Snippet> deleted = new();

    public Snippet[] Items { get; private set; } = [];
    // How many deletions Undo can still take back.
    public int Deleted => deleted.Count;

    public async Task Load() => Items = await mail.Snippets(accountId);

    // A match in the name comes before one in the text.
    public Snippet[] Find(string words)
    {
        bool Has(string text) => text.Contains(words, StringComparison.CurrentCultureIgnoreCase);
        return [.. Items.Where(s => Has(s.Name) || Has(s.Text)).OrderBy(s => !Has(s.Name))];
    }

    // Stores the edit or fails with what has to change first. A failure stores nothing and leaves the text in the edit.
    public async Task Save(SnippetEdit edit)
    {
        var (before, known) = (edit.Original, Items);
        if (before != null) Check(before);
        try
        {
            Items = await (before == null ? mail.AddSnippet(accountId, edit.Name, edit.Text) : mail.SaveSnippet(before, edit.Name, edit.Text));
        }
        catch (MailException e) when (e.Code == "invalid") { throw new MailException(edit.Problem(known.Length)); }
        catch (MailException e) when (e.Code is "conflict" or "unavailable")
        {
            await Load();
            if (before == null || Items.Contains(before)) throw new MailException("snippetTaken");
            // The stored snippet is gone, or newer than what was opened. Saving again adds this text and replaces nothing.
            edit.Original = null;
            throw new MailException(e.Code == "conflict" ? "snippetChanged" : "snippetGone");
        }
        var stored = Items.FirstOrDefault(s => before != null ? s.Id == before.Id : known.All(k => k.Id != s.Id)) ?? throw new MailException("internal");
        (edit.Original, edit.Name, edit.Text) = (stored, stored.Name, stored.Text);
    }

    public async Task Delete(Snippet snippet)
    {
        Check(snippet);
        try { Items = await mail.DeleteSnippet(snippet); }
        catch (MailException e) when (e.Code is "conflict" or "unavailable")
        {
            await Load();
            // One that is gone already is deleted, as asked. A newer version stays until somebody has seen it.
            if (e.Code == "conflict") throw;
        }
        deleted.Push(snippet);
    }

    // Brings back the latest deleted snippet. To the engine it is a new one, with an ID of its own.
    public async Task<Snippet> Undo()
    {
        var lost = deleted.Peek();
        var edit = new SnippetEdit { Name = lost.Name, Text = lost.Text };
        await Save(edit);
        deleted.Pop();
        return edit.Original!;
    }

    private void Check(Snippet snippet)
    {
        if (snippet.AccountId != accountId) throw new MailException("wrongAccount");
    }
}
