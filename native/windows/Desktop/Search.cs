using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

// The search field takes the place of the title while it is in use.
internal sealed partial class Workspace
{
    private readonly Grid finder = new() { ColumnSpacing = 4, Visibility = Visibility.Collapsed };
    private readonly AutoSuggestBox search = new() { UpdateTextOnSelect = false };
    private readonly MenuFlyout searches = new();
    private readonly ToggleMenuFlyoutItem relatedSearch = new() { Text = "Include related results" };
    private QuerySlot online => results.Provider;
    private ProviderSearch? providerSearch;
    private Button findMore = null!;
    private bool providerBusy;
    private SavedSearch[] saved = [];
    private (Mail Store, Account[] Accounts, string? Id, SearchPosition? Position)? savedOrigin;
    private bool searching, settingQuery;
    private SearchPosition? beforeSearch;
    private SearchReturn? returningFromSearch;
    private bool composing;

    // AutoSuggestBox can publish the last edit after Escape has already
    // dismissed it. A hidden field never scopes a refresh or a reply.
    private string Query => searching ? search.Text.Trim() : "";
    private (Mail Store, Account[] Accounts, string? Id) SearchMailbox => (mail, accounts, AccountId);

    private void UpdateSearchScope()
    {
        var hint = SearchSession.Hint(accounts, AccountId);
        if (search.PlaceholderText == hint) return;
        search.PlaceholderText = hint;
        AutomationProperties.SetName(search, hint);
    }

    private Grid BuildSearch()
    {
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
            if (e.ChosenSuggestion is TextBlock { Tag: SavedSearch choice })
                await Run(() => OpenSavedSearch(choice));
            else if (e.ChosenSuggestion == null)
                await Run(() => SearchProvider(moreOnly: false));
        };
        var filter = IconButton("\uE71C", "Search filters");
        filter.Flyout = searches;
        searches.Opening += (_, _) =>
        {
            relatedSearch.IsChecked = SearchFilters.Parse(Query).Related;
            relatedSearch.IsEnabled = !composing && (relatedSearch.IsChecked ||
                System.Text.Encoding.UTF8.GetByteCount(SearchFilters.ToggleRelated(Query)) <= 2048);
        };
        relatedSearch.Click += (_, _) => _ = Run(() => Find(SearchFilters.ToggleRelated(Query), edit: true));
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

    private SearchPosition? SelectedPosition(string? account)
    {
        if (!results.Matches(mail, accounts, AccountId, Query)) return null;
        if (list.SelectedItems.Count == 0) return returningFromSearch?.Pending(navigationInput, listInput, account);
        if (list.SelectedItems.Count != 1 || Selected is not Entry { Source: Row row } selected) return null;
        double? top = RowTop(selected, visible: true);
        var inbox = ShowingInboxCoverage ? arrivals.Capture() : null;
        Entry? first = top == null && inbox != null && listScroller is { VerticalOffset: >= 1 }
            ? FirstVisibleInboxRow() : null;
        return SearchPosition.Capture(row, account, top, inbox, first?.Source as Row,
            first == null ? null : RowTop(first), HasFocus(newMail), atStart: listScroller is { VerticalOffset: < 1 });
    }

    private void Searching(bool on)
    {
        results.CancelFocus();
        if (!on) { beforeSearch = null; savedOrigin = null; }
        else if (!searching && place.Kind == Kind.Mail) beforeSearch = SelectedPosition(AccountId);
        if (on && !searching && search.Text.Length > 0) search.Text = "";
        searching = on;
        if (on) UpdateSearchScope();
        else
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

    // Opening a bookmark from All accounts narrows the results. Keep the
    // other bookmarks available, including copies that share the same name.
    private bool FromAllAccounts => savedOrigin is { } origin && origin.Store == mail && origin.Id == chosen;
    private string? SavedSearchAccount => FromAllAccounts ? null : AccountId;

    private SearchPosition? RestoreSearchMailbox()
    {
        if (!FromAllAccounts || savedOrigin is not { } origin)
            return results.InMailbox(mail, accounts, AccountId) ? beforeSearch : null;
        // A single remaining account hides the selection until a second one is added.
        if (chosen != null) SelectMailbox(null);
        // A refreshed account list can invalidate the row without changing
        // the folder the user should return to.
        return origin.Accounts == accounts ? origin.Position : null;
    }

    private async Task CloseSearch()
    {
        var previous = RestoreSearchMailbox();
        Searching(false);
        await Load(reset: true, focus: true, position: previous);
    }

    private async Task OpenSavedSearch(SavedSearch choice)
    {
        bool Current() => !closing && choice.Current(accounts, SavedSearchAccount) && saved.Contains(choice);
        if (!Current()) return;
        var narrow = choice.AccountId != AccountId;
        if (narrow && (!await Leave(Current) || !Current())) return;
        if (!await ShowSearch() || !Current()) return;
        // A copy selected from All accounts temporarily narrows both the
        // local list and any subsequent request to search the provider.
        if (narrow)
        {
            var position = FromAllAccounts && savedOrigin is { } origin
                ? origin.Accounts == accounts ? origin.Position : null
                : beforeSearch;
            savedOrigin = (mail, accounts, choice.AccountId, position);
            SelectMailbox(choice.AccountId);
        }
        await ApplyQuery(choice.Query, edit: false, reset: narrow);
    }

    private async Task Find(string query, bool edit = false, Func<bool>? current = null)
    {
        var scope = SearchMailbox;
        if (!await ShowSearch() || scope != SearchMailbox || current?.Invoke() == false) return;
        await ApplyQuery(query, edit);
    }

    private async Task ApplyQuery(string query, bool edit, bool reset = false)
    {
        online.Cancel();
        search.ItemsSource = null;
        composing = false;
        settingQuery = true;
        try { search.Text = query; }
        finally { settingQuery = false; }
        if (edit)
        {
            results.CancelFocus();
            Enter(search);
        }
        await Load(focus: !edit, reset: reset);
    }

    private void SuggestSearches()
    {
        var query = Query;
        // Attaching a new empty array still makes the suggestion popup lay
        // itself out while the local results are appearing.
        TextBlock[] matches = query == "" ? [] : saved
            .Where(item => item.Name.Contains(query, StringComparison.CurrentCultureIgnoreCase))
            .Select(item => new TextBlock { Text = item.Title, Tag = item }).ToArray();
        if (matches.Length != 0) search.ItemsSource = matches;
        else if (search.ItemsSource != null) search.ItemsSource = null;
    }

    private async Task LoadSearches()
    {
        PrepareResults();
        var source = results.Saved.Start();
        var scope = SearchMailbox;
        bool Current() => results.Saved.Active(source) && scope == SearchMailbox && !closing;
        try
        {
            var rows = await mail.SavedSearches(accounts, SavedSearchAccount);
            if (Current()) SetSearches(rows);
        }
        catch (Exception) when (!Current()) { }
        finally { results.Saved.Finish(source); }
    }

    private void SetSearches(SavedSearch[] rows)
    {
        saved = rows.OrderBy(s => s.Title).ToArray();
        if (saved.Length == 0) search.ItemsSource = null;
        else if (searching && HasFocus(search)) SuggestSearches();
        searches.Items.Clear();
        searches.Items.Add(relatedSearch);
        searches.Items.Add(Choice("Set filters…", ChooseFilters));
        searches.Items.Add(Choice("Save this search…", SaveSearch));
        if (saved.Length == 0) return;
        searches.Items.Add(new MenuFlyoutSeparator());
        foreach (var row in saved) searches.Items.Add(Choice(row.Title, () => OpenSavedSearch(row)));
    }

    private async Task SaveSearch()
    {
        var query = Query;
        if (query == "") { Notify("Enter a search or set filters first."); return; }
        var scope = SearchMailbox;
        var box = Input("Name");
        if (!await Ask("Save this search", Column(12, Theme.Text(query, Theme.Secondary), box), "Save") || box.Text.Trim() is not { Length: > 0 } name) return;
        if (scope != SearchMailbox || closing) return;
        await EditSearch(Scope.Select(account => account.Id).ToArray(), name, query, remove: false);
    }

    private Task RemoveSavedSearch(SavedSearch row)
    {
        if (closing || !row.Current(accounts, SavedSearchAccount)) return Task.CompletedTask;
        if (saved.Contains(row)) return EditSearch(row.AccountIds, row.Name, row.Query, remove: true);
        Notify("Saved searches changed. Check the list and try again.");
        return Task.CompletedTask;
    }

    private async Task EditSearch(string[] owners, string name, string query, bool remove)
    {
        var scope = SearchMailbox;
        bool Current() => scope == SearchMailbox && !closing;
        try
        {
            await mail.EditSavedSearch(owners, name, query, remove);
            if (!remove && Current()) Notify("Search saved.");
        }
        catch (MailException e) when (e.Code == "conflict")
        {
            if (Current()) Notify(remove ? "That search changed. Check it before removing it."
                : "A different search already uses that name. Choose another name.");
        }
        finally
        {
            // After a storage error, a copy may have changed in just one mailbox.
            if (Current())
            {
                SetSearches([]);
                await LoadSearches();
                if (remove && Current() && !MailShown) await ShowSettings();
            }
        }
    }

    // A second dialog opened by the palette can leave focus on the closed
    // palette's parent. Remember the keyboard cursor before either dialog opens.
    private Action? CaptureMailFocus()
    {
        var key = FocusedRow?.Key;
        bool field = searching && HasFocus(search);
        if (!field && key == null) return null;
        // Undo can restore a selection quietly while the dialog is open.
        var selection = list.SelectedItems.OfType<Entry>().Select(row => row.Key).ToHashSet();
        var origin = (SearchMailbox, place, Query, searching, results.Generation, results.SelectionVersion, composer);
        return () =>
        {
            if (closing || dialog != null || !MailShown || OverlayOpen || listPane.Visibility != Visibility.Visible ||
                origin != (SearchMailbox, place, Query, searching, results.Generation, results.SelectionVersion, composer)) return;
            if (field) Enter(search);
            else if (selection.SetEquals(list.SelectedItems.OfType<Entry>().Select(item => item.Key)) &&
                     Rows.FirstOrDefault(item => item.Key == key) is Entry row)
                FocusList(row, tryRealized: true);
        };
    }

    private Task ChooseFilters() => ChooseFilters(CaptureMailFocus());

    private async Task ChooseFilters(Action? restoreFocus)
    {
        var scope = SearchMailbox;
        TextBox from = Input("From"), to = Input("To"), subject = Input("Subject"), words = Input("Contains");
        foreach (var field in new[] { from, to, subject, words })
            AutomationProperties.SetName(field, (string)field.Header);
        var today = DateOnly.FromDateTime(DateTime.Today);
        DateOnly first = today.AddYears(-100), last = today.AddYears(100);
        CalendarDatePicker Picker(string name) => new() { Header = name, MinDate = Noon(first), MaxDate = Noon(last) };
        CalendarDatePicker after = Picker("On or after"), before = Picker("Before");
        CheckBox related = new() { Content = "Include related results from this device" };
        CheckBox files = new() { Content = "Has attachments" }, unread = new() { Content = "Unread" }, starred = new() { Content = "Starred" };
        static DateTimeOffset Noon(DateOnly day) => new(day.ToDateTime(new(12, 0)));
        void Set(SearchFilters filters)
        {
            filters = filters.WithDatesIn(first, last);
            (from.Text, to.Text, subject.Text, words.Text) = (filters.From, filters.To, filters.Subject, filters.Words);
            (files.IsChecked, unread.IsChecked, starred.IsChecked) = (filters.Attachment, filters.Unread, filters.Starred);
            related.IsChecked = filters.Related;
            after.Date = filters.After is DateOnly start ? Noon(start) : null;
            before.Date = filters.Before is DateOnly end ? Noon(end) : null;
        }
        static DateOnly? Chosen(CalendarDatePicker picker) => picker.Date is DateTimeOffset day ? DateOnly.FromDateTime(day.Date) : null;
        SearchFilters Read() => new(from.Text, to.Text, subject.Text, words.Text, Chosen(after), Chosen(before),
            files.IsChecked == true, unread.IsChecked == true, starred.IsChecked == true, related.IsChecked == true);
        var query = Query;
        var generation = results.Generation;
        var editing = searching;
        bool Current() => !closing && scope == SearchMailbox && editing == searching && generation == results.Generation && query == Query;
        Set(SearchFilters.Parse(query));
        var form = Column(12);
        foreach (var item in new UIElement[] { from, to, subject, words, related, Line(after, before), Theme.Text("Dates use UTC.", Theme.Secondary),
            files, unread, starred }) form.Children.Add(item);

        // The ordinary filters are usable while the mailbox settings load.
        if (dialog != null) return;
        var panel = new ContentDialog
        {
            Title = "Search filters",
            Content = new ScrollViewer { Content = form, Padding = new(0, 0, 16, 0) },
            PrimaryButtonText = "Search", CloseButtonText = "Cancel", DefaultButton = ContentDialogButton.Primary
        };
        // The dialog can remain on screen briefly after Enter or Escape.
        var open = true;
        bool Editing() => open && Current();
        panel.Closing += (_, _) =>
        {
            open = false;
            results.FilterSuggestions.Cancel();
        };
        var answer = Show(panel);
        async Task OfferDescription()
        {
            foreach (var account in Scope.ToArray())
            {
                if (!Editing()) return;
                MailStatus status;
                try { status = await mail.Status(account.Id); }
                catch (MailException) { continue; }
                if (!Editing()) return;
                if (!status.LocalAI) continue;
                var wish = Input("Describe the mail");
                wish.PlaceholderText = "Unread mail from Kim with attachments";
                AutomationProperties.SetName(wish, "Describe the mail");
                SuggestedFilters? suggestion = null;
                wish.TextChanging += (_, _) =>
                {
                    results.FilterSuggestions.Cancel();
                    if (suggestion == null) return;
                    var manual = suggestion.Manual(Read());
                    suggestion = null;
                    Set(manual);
                };
                foreach (var input in new[] { from, to, subject, words })
                    input.TextChanging += (_, _) => results.FilterSuggestions.Cancel();
                foreach (var flag in new[] { files, unread, starred, related })
                {
                    flag.Checked += (_, _) => results.FilterSuggestions.Cancel();
                    flag.Unchecked += (_, _) => results.FilterSuggestions.Cancel();
                }
                foreach (var date in new[] { after, before })
                    date.DateChanged += (_, _) => results.FilterSuggestions.Cancel();
                form.Children.Add(wish);
                form.Children.Add(Action("Fill in filters", async () =>
                {
                    var text = wish.Text.Trim();
                    if (text.Length == 0 || !Editing()) return;
                    var original = Read();
                    await results.SuggestFilters(original, ct => mail.DescribeSearch(account.Id, text, ct), filters =>
                    {
                        if (!Editing() || wish.Text.Trim() != text || Read() != original) return;
                        filters = filters with { Related = original.Related };
                        suggestion = new(suggestion?.Manual(original) ?? original, filters);
                        Set(filters);
                    }, work.Token);
                }));
                return;
            }
        }
        _ = Run(OfferDescription);
        try
        {
            var result = await answer;
            if (!Current()) return;
            if (result != ContentDialogResult.Primary)
            {
                restoreFocus?.Invoke();
                return;
            }
        }
        finally
        {
            if (open) results.FilterSuggestions.Cancel();
            open = false;
        }
        await Find(Read().ToQuery());
    }

    private void ShowProviderProgress()
    {
        var progress = providerSearch;
        bool moreOnline = progress?.More == true;
        if (!moreOnline && findMore.Visibility == Visibility.Visible && HasFocus(findMore))
            search.Focus(FocusState.Keyboard);
        findMore.Visibility = Shown(moreOnline);
        if (progress == null || providerBusy)
        {
            SetNote(providerNote, providerBusy ? "Searching the server…" : "");
            return;
        }
        var notes = progress.Errors.ToList();
        if (Scope.Any(a => a.Standard)) notes.Add("IMAP and POP3 mailboxes are searched on this device only.");
        if (progress.Limited) notes.Add("The server couldn’t return all results for this search.");
        SetNote(providerNote, string.Join("\n", notes));
    }

    // Only Enter starts an online search. Typing and local paging stay on this device.
    private async Task SearchProvider(bool moreOnly)
    {
        if (!searching || composing || providerBusy) return;
        PrepareResults();
        if (moreOnly && providerSearch?.More != true) return;
        var query = Query;
        if (query == "" || !Scope.Any(a => a.SearchesOnline))
        {
            await Load(focus: true);
            return;
        }
        bool first = providerSearch?.Pending != true;
        if (first) providerSearch = new(query, Scope);
        var progress = providerSearch!;
        var source = online.Start();
        long generation = results.Generation;
        bool Current() => online.Active(source) && !closing && searching && !composing &&
            progress == providerSearch && results.Matches(mail, accounts, AccountId, Query);
        async Task<SyncPage> FetchPage(Account account, string text)
        {
            var token = await auth.Token(account, source.Token);
            if (!Current()) throw new OperationCanceledException();
            return await mail.RemoteSearch(account.Id, token, text, source.Token);
        }
        providerBusy = true;
        ShowProviderProgress();
        using var canceled = source.Token.Register(() =>
        {
            providerBusy = false;
            if (!closing && searching && generation == results.Generation)
                ShowProviderProgress();
            else SetNote(providerNote, "");
        });
        try
        {
            if (!moreOnly) await Load(focus: first);
            await progress.Advance(moreOnly, FetchPage, Current, changed =>
                pages.RefreshWhenIdle(Current, () => Load(added: changed)));
        }
        catch (Exception) when (!Current()) { }
        finally
        {
            if (online.Active(source))
            {
                providerBusy = false;
                if (Current()) ShowProviderProgress();
            }
            online.Finish(source);
        }
    }
}
