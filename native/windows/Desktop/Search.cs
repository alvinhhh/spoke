using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

// The search field takes the place of the title while it is in use.
internal sealed partial class Workspace
{
    private readonly Grid finder = new() { ColumnSpacing = 4, Visibility = Visibility.Collapsed };
    private readonly AutoSuggestBox search = new() { PlaceholderText = "Search all mail", UpdateTextOnSelect = false };
    private readonly MenuFlyout searches = new();
    private QuerySlot online => results.Provider;
    private Dictionary<string, string> saved = [];
    private bool searching, settingQuery;
    private bool composing;

    // AutoSuggestBox can publish the last edit after Escape has already
    // dismissed it. A hidden field never scopes a refresh or a reply.
    private string Query => searching ? search.Text.Trim() : "";
    private (Mail Store, Account[] Accounts, string? Id) SearchMailbox => (mail, accounts, AccountId);

    private Grid BuildSearch()
    {
        AutomationProperties.SetName(search, "Search all mail");
        search.VerticalAlignment = VerticalAlignment.Center;
        // An IME can leave the last syllable uncommitted during a long pause.
        // Search the visible text locally, but keep suggestions and remote search off until commit.
        TextBox? input = null;
        bool suggestOnCommit = false;
        void EndComposition()
        {
            if (!composing) return;
            composing = false;
            SearchEdited();
            if (suggestOnCommit && HasFocus(search)) SuggestSearches();
        }
        search.LostFocus += (_, _) => ShowGuideKeys(false);
        search.GotFocus += (_, e) =>
        {
            draftReads.Cancel();
            ShowGuideKeys(true);
            if (e.OriginalSource is not TextBox box) return;
            results.CancelFocus();
            if (box == input) return;
            input = box;
            box.TextCompositionStarted += (_, _) =>
            {
                if (!searching || closing) return;
                results.CancelFocus();
                composing = true;
                suggestOnCommit = false;
                online.Cancel();
            };
            box.TextCompositionEnded += (_, _) => EndComposition();
            box.LostFocus += (_, _) => EndComposition();
        };
        // Text changes immediately. WinUI delays TextChanged to coalesce suggestions.
        search.RegisterPropertyChangedCallback(AutoSuggestBox.TextProperty, (_, _) => SearchEdited());
        search.TextChanged += (_, e) =>
        {
            if (!searching || closing || e.Reason != AutoSuggestionBoxTextChangeReason.UserInput || !e.CheckCurrent()) return;
            if (composing) suggestOnCommit = true;
            else SuggestSearches();
        };
        search.QuerySubmitted += async (_, e) =>
        {
            if (!searching || composing) return;
            if (e.ChosenSuggestion is string name)
            {
                if (saved.TryGetValue(name, out var query)) await Run(() => Find(query));
            }
            else await Run(SearchProvider);
        };
        var filter = IconButton("\uE71C", "Search filters");
        filter.Flyout = searches;
        var close = Action("Cancel", CloseSearch, quiet: true);
        Name(close, "Close search", "Esc");
        finder.ColumnDefinitions.Add(new());
        finder.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        finder.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        Place(finder, search, 0);
        Place(finder, filter, 0, 1);
        Place(finder, close, 0, 2);
        return finder;
    }

    private void SearchEdited()
    {
        if (!searching || closing || mail == null || settingQuery) return;
        ShowGuideKeys(HasFocus(search));
        results.CancelFocus();
        if (results.Matches(mail, accounts, AccountId, Query)) return;
        PrepareResults();
        _ = Run(() => results.AfterEdit(TimeSpan.FromMilliseconds(composing ? 140 : 35), () =>
            searching && !closing && results.Matches(mail, accounts, AccountId, Query)
                ? Load() : Task.CompletedTask));
    }

    private void Searching(bool on)
    {
        results.CancelFocus();
        if (on && !searching && search.Text.Length > 0) search.Text = "";
        searching = on;
        if (!on)
        {
            composing = false;
            online.Cancel();
            search.Text = "";
            search.ItemsSource = null;
        }
        finder.Visibility = Shown(on);
        title.Visibility = heading.Visibility = Shown(!on);
        ArrangeList();
        find.Visibility = Shown(!on);
    }

    // Results appear in the list, so a message, a draft on the page or the settings give way first.
    private async Task<bool> ShowSearch()
    {
        draftReads.Cancel();
        if (!panes && !await Leave()) return false;
        LeaveConfirmation();
        if (!MailShown) await CloseSettings();
        if (!panes) ShowDetail(false);
        if (!searching) Searching(true);
        return true;
    }

    private async Task OpenSearch()
    {
        if (await ShowSearch())
        {
            results.CancelFocus();
            Enter(search);
        }
    }

    private async Task CloseSearch()
    {
        Searching(false);
        await Load(reset: true, focus: true);
    }

    private async Task Find(string query)
    {
        var scope = SearchMailbox;
        if (!await ShowSearch() || scope != SearchMailbox) return;
        online.Cancel();
        SetNote(providerNote, "");
        search.ItemsSource = null;
        composing = false;
        settingQuery = true;
        try { search.Text = query; }
        finally { settingQuery = false; }
        await Load(focus: true);
    }

    private void SuggestSearches()
    {
        var query = Query;
        // Attaching a new empty array still makes the suggestion popup lay
        // itself out while the local results are appearing.
        string[] matches = query == "" ? [] : saved.Keys.Where(n => n.Contains(query, StringComparison.CurrentCultureIgnoreCase)).ToArray();
        if (matches.Length != 0) search.ItemsSource = matches;
        else if (search.ItemsSource != null) search.ItemsSource = null;
    }

    private async Task LoadSearches()
    {
        PrepareResults();
        var source = results.Saved.Start();
        var scope = SearchMailbox;
        bool Current() => results.Saved.Active(source) && scope == SearchMailbox && !closing;
        var all = new Dictionary<string, string>();
        try
        {
            foreach (var account in Scope.ToArray())
            {
                var found = await mail.Searches(account.Id);
                if (!Current()) return;
                foreach (var (name, query) in found) all[name] = query;
            }
            SetSearches(all);
        }
        catch (Exception) when (!Current()) { }
        finally { results.Saved.Finish(source); }
    }

    private void SetSearches(Dictionary<string, string> all)
    {
        saved = all;
        if (saved.Count == 0) search.ItemsSource = null;
        else if (searching && HasFocus(search)) SuggestSearches();
        searches.Items.Clear();
        searches.Items.Add(Choice("Set filters…", ChooseFilters));
        searches.Items.Add(Choice("Save this search…", SaveSearch));
        if (saved.Count == 0) return;
        searches.Items.Add(new MenuFlyoutSeparator());
        foreach (var (name, query) in saved.OrderBy(s => s.Key)) searches.Items.Add(Choice(name, () => Find(query)));
    }

    private async Task SaveSearch()
    {
        var query = Query;
        if (query == "") { Notify("Enter a search or set filters first."); return; }
        var scope = SearchMailbox;
        var box = Input("Name");
        if (!await Ask("Save this search", Column(12, Theme.Text(query, Theme.Secondary), box), "Save") || box.Text.Trim() is not { Length: > 0 } name) return;
        if (scope != SearchMailbox) return;
        foreach (var account in Scope.ToArray())
        {
            await mail.SaveSearch(account.Id, name, query);
            if (scope != SearchMailbox) return;
        }
        await LoadSearches();
        if (scope == SearchMailbox) Notify("Search saved.");
    }

    private async Task ChooseFilters()
    {
        var scope = SearchMailbox;
        TextBox from = Input("From"), to = Input("To"), subject = Input("Subject"), words = Input("Contains");
        var after = new CalendarDatePicker { Header = "On or after" };
        var before = new CalendarDatePicker { Header = "Before" };
        CheckBox files = new() { Content = "Has attachments" }, unread = new() { Content = "Unread" }, starred = new() { Content = "Starred" };
        void Set(SearchFilters filters)
        {
            (from.Text, to.Text, subject.Text, words.Text) = (filters.From, filters.To, filters.Subject, filters.Words);
            (files.IsChecked, unread.IsChecked, starred.IsChecked) = (filters.Attachment, filters.Unread, filters.Starred);
            static DateTimeOffset? Noon(DateOnly? day) => day is DateOnly value ? new DateTimeOffset(value.ToDateTime(new(12, 0))) : null;
            (after.Date, before.Date) = (Noon(filters.After), Noon(filters.Before));
        }
        static DateOnly? Chosen(CalendarDatePicker picker) => picker.Date is DateTimeOffset day ? DateOnly.FromDateTime(day.Date) : null;
        Set(SearchFilters.Parse(Query));
        var form = Column(12);
        string? local = null;
        foreach (var account in Scope.ToArray())
        {
            var status = await mail.Status(account.Id);
            if (scope != SearchMailbox) return;
            if (status.LocalAI) { local = account.Id; break; }
        }
        if (local != null)
        {
            var wish = Input("Describe the mail");
            wish.PlaceholderText = "Unread mail from Kim with attachments";
            form.Children.Add(wish);
            form.Children.Add(Action("Fill in filters", async () =>
            {
                if (wish.Text.Trim().Length == 0 || scope != SearchMailbox) return;
                var found = await mail.DescribeSearch(local, wish.Text.Trim(), work.Token);
                if (scope != SearchMailbox) return;
                Set(new(found.From ?? "", found.To ?? "", found.Subject ?? "", found.Text ?? "", null, null, found.HasAttachment, found.Unread, found.Starred));
            }));
        }
        foreach (var item in new UIElement[] { from, to, subject, words, Line(after, before), Theme.Text("Dates are UTC days.", Theme.Secondary),
            files, unread, starred }) form.Children.Add(item);
        if (!await Ask("Search filters", new ScrollViewer { Content = form, Padding = new(0, 0, 16, 0) }, "Search")) return;
        if (scope != SearchMailbox) return;
        await Find(new SearchFilters(from.Text.Trim(), to.Text.Trim(), subject.Text.Trim(), words.Text.Trim(), Chosen(after), Chosen(before),
            files.IsChecked == true, unread.IsChecked == true, starred.IsChecked == true).ToQuery());
    }

    // Enter asks Google or Microsoft for older matches. Typing alone never leaves the device.
    private async Task SearchProvider()
    {
        if (composing) return;
        PrepareResults();
        var query = Query;
        var source = online.Start();
        bool Current() => online.Active(source) && searching && results.Matches(mail, accounts, AccountId, Query);
        using var canceled = source.Token.Register(() => SetNote(providerNote, ""));
        var scope = Scope.ToArray();
        var problems = new List<string>();
        try
        {
            await Load(focus: true);
            if (!Current()) return;
            if (query == "" || !scope.Any(a => a.SearchesOnline)) return;
            if (scope.Any(a => a.Standard)) problems.Add("IMAP and POP3 mailboxes are searched on this device only.");
            SetNote(providerNote, "Searching the server…");
            foreach (var account in scope.Where(a => a.SearchesOnline))
                try
                {
                    if (!Current()) return;
                    var token = await auth.Token(account, source.Token);
                    if (!Current()) return;
                    var page = await mail.RemoteSearch(account.Id, token, query, source.Token);
                    if (!Current()) return;
                    if (page.Changed > 0) await Load();
                    if (page.More) problems.Add($"{account.Email}: only the first results are shown. Add a word or filter to narrow them.");
                }
                catch (MailException e) { problems.Add($"{account.Email}: {e.Message}"); }
        }
        catch (Exception) when (!Current()) { }
        finally
        {
            if (Current()) SetNote(providerNote, string.Join("\n", problems));
            online.Finish(source);
        }
    }
}
