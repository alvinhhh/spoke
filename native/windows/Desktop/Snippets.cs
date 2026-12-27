using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Windows.System;

namespace Spoke.Desktop;

// Short texts kept for one mailbox. The message editor inserts them, and Settings opens the same list to look after them.
internal sealed partial class Workspace
{
    private enum Step { Close, Insert, Add, Edit }

    // Set while a snippet is written. True means that its text is not saved yet, so the window has to stay open.
    private Func<bool>? unsavedSnippet;

    // Dialogs keep one width, so they do not jump while a list is filtered or a line gets longer.
    private double DialogWidth => Math.Clamp(root.ActualWidth - 96, 240, 500);

    private async Task InsertSnippet()
    {
        if (finishing || composer is not Editing open) return;
        if (await ShowSnippets(open.Account, open) is Snippet snippet) Insert(open, snippet);
        if (composer == open) Enter(open.Body);
    }

    // Goes in like pasted text, at the cursor or over the selection, and Ctrl+Z in the message takes it back.
    private static void Insert(Editing open, Snippet snippet) => open.Session.Insert(snippet, text =>
    {
        int at = open.Body.SelectionStart;
        open.Body.SelectedText = text;
        open.Body.Select(at + text.Length, 0);
    });

    // The list and the form for one snippet take turns, because Windows shows one dialog at a time. Returns the snippet to insert
    // into the message the list was opened for, unless that message was closed meanwhile.
    private async Task<Snippet?> ShowSnippets(Account account, Editing? message = null)
    {
        var saved = new SnippetList(mail, account.Id);
        await saved.Load();
        Snippet? current = null;
        string query = "";
        try
        {
            while (!closing && composer == message)
            {
                (var step, current, query) = await ChooseSnippet(saved, account, current, query, message != null);
                if (step == Step.Insert && composer == message) return current;
                if (step is not (Step.Add or Step.Edit)) return null;
                var edit = new SnippetEdit(step == Step.Edit ? current : null);
                await WriteSnippet(saved, account, edit);
                current = edit.Original ?? current;
                if (query.Length > 0 && edit.Original is Snippet stored && !saved.Find(query.Trim()).Any(s => s.Id == stored.Id))
                    query = "";
            }
            return null;
        }
        finally { OfferSnippets(saved); }
    }

    private async Task<(Step Step, Snippet? Snippet, string Query)> ChooseSnippet(
        SnippetList saved, Account account, Snippet? current, string query, bool inserting)
    {
        var filter = new TextBox { PlaceholderText = "Find a snippet", Text = query };
        AutomationProperties.SetName(filter, "Find a snippet");
        AutomationProperties.SetAcceleratorKey(filter, "Ctrl+F");
        ToolTipService.SetToolTip(filter, Hint("Find a snippet", "Ctrl+F"));
        var rows = new ListView { MinHeight = 120, MaxHeight = 360 };
        AutomationProperties.SetName(rows, "Snippets");
        var none = Theme.Text("", Theme.Secondary);
        var note = DialogNote();
        var window = new ContentDialog
        {
            Title = "Snippets for " + account.Email, PrimaryButtonText = inserting ? "Insert" : "Edit",
            CloseButtonText = inserting ? "Cancel" : "Done", DefaultButton = ContentDialogButton.None
        };
        Step step = Step.Close, accept = inserting ? Step.Insert : Step.Edit;
        Button add = null!, edit = null!, delete = null!, undo = null!;
        Snippet[] found = [];
        string words = "";
        bool busy = false, composing = false, picked = false, filling = false;
        Snippet? Chosen() => found.ElementAtOrDefault(rows.SelectedIndex);
        Func<Task> Leave(Step next) => Do(() =>
        {
            if (busy || composing) return;
            if (next is Step.Insert or Step.Edit)
            {
                bool changed = Refresh();
                if (Chosen() == null || (changed && !HasFocus(filter))) return;
            }
            step = next;
            window.Hide();
        });

        // Text can change before its notification arrives. Never act on results for older text.
        bool Refresh()
        {
            if (filter.Text.Trim() == words) return false;
            Fill(picked ? Chosen() : null);
            return true;
        }

        // Selects the given snippet, or the row at the given place if it is not listed.
        void Fill(Snippet? select = null, int place = 0)
        {
            words = filter.Text.Trim();
            found = saved.Find(words);
            filling = true;
            try
            {
                rows.Items.Clear();
                foreach (var snippet in found) rows.Items.Add(Row(snippet));
                int at = Array.FindIndex(found, s => s.Id == select?.Id);
                picked = at >= 0;
                rows.SelectedIndex = picked ? at : Math.Min(place, found.Length - 1);
            }
            finally { filling = false; }
            if (rows.SelectedItem != null) rows.ScrollIntoView(rows.SelectedItem);
            none.Text = saved.Items.Length == 0 ? "No snippets yet." : "No matches.";
            none.Visibility = Shown(found.Length == 0);
            filter.Visibility = Shown(saved.Items.Length > 0);
            window.IsPrimaryButtonEnabled = edit.IsEnabled = delete.IsEnabled = found.Length > 0;
        }

        ListViewItem Row(Snippet snippet)
        {
            TextBlock name = Theme.Text(snippet.Name), text = Theme.Text(Flat(snippet.Text.Length > 200 ? snippet.Text[..200] : snippet.Text), Theme.Secondary);
            name.TextWrapping = text.TextWrapping = TextWrapping.NoWrap;
            name.TextTrimming = text.TextTrimming = TextTrimming.CharacterEllipsis;
            var row = new ListViewItem { Content = Column(0, name, text), Padding = new(12, 6, 12, 6) };
            AutomationProperties.SetName(row, $"{name.Text}, {text.Text}");
            ToolTipService.SetToolTip(row, Hint(inserting ? "Insert snippet" : "Edit snippet", "Enter"));
            row.Tapped += (_, _) => { if (Chosen()?.Id == snippet.Id) picked = true; };
            row.DoubleTapped += async (_, e) =>
            {
                e.Handled = true;
                if (!Refresh() && Chosen()?.Id == snippet.Id) await Run(Leave(accept));
            };
            return row;
        }

        // The rows were replaced, so the focus goes back to where it was working.
        void Refocus(bool list)
        {
            rows.UpdateLayout();
            if (saved.Items.Length == 0) add.Focus(FocusState.Programmatic);
            else if (found.Length == 0) filter.Focus(FocusState.Programmatic);
            else if (list && rows.SelectedItem is ListViewItem row)
            {
                rows.ScrollIntoView(row);
                rows.UpdateLayout();
                if (!row.Focus(FocusState.Programmatic)) rows.Focus(FocusState.Programmatic);
            }
        }

        // Problems show inside the dialog, because the notice of the window is behind it.
        async Task Attempt(Func<Task> work)
        {
            if (busy) return;
            busy = true;
            try { await work(); }
            catch (MailException e)
            {
                Say(note, e.Message, InfoBarSeverity.Error, saved.Deleted > 0 ? undo : null);
                Fill(Chosen());
                Refocus(list: true);
            }
            finally { busy = false; }
        }

        Task Delete() => Attempt(async () =>
        {
            if (composing || Refresh()) return;
            if (Chosen() is not Snippet snippet) return;
            var (place, inside) = (rows.SelectedIndex, HasFocus(rows));
            await saved.Delete(snippet);
            Say(note, $"“{snippet.Name}” deleted.", action: undo);
            Fill(place: place);
            Refocus(inside);
        });

        Task Restore() => Attempt(async () =>
        {
            if (saved.Deleted == 0) return;
            var snippet = await saved.Undo();
            filter.Text = "";
            Say(note, $"“{snippet.Name}” is back.", action: saved.Deleted > 0 ? undo : null);
            Fill(snippet);
            Refocus(list: true);
        });

        add = Action("New", Leave(Step.Add), quiet: true);
        edit = Action("Edit", Leave(Step.Edit), quiet: true);
        delete = Action("Delete", Delete, quiet: true);
        undo = Action("Undo", Restore, quiet: true);
        Name(add, "New snippet", "Ctrl+N");
        Name(edit, "Edit snippet", "F2");
        Name(delete, "Delete snippet", "Delete");
        Name(undo, "Undo", "Ctrl+Z");

        // Only a deliberate choice outranks a better name match as the query changes.
        rows.SelectionChanged += (_, _) => { if (!filling) picked = Chosen() != null; };
        filter.TextChanged += (_, _) => Refresh();
        filter.TextCompositionStarted += (_, _) => composing = true;
        filter.TextCompositionEnded += (_, _) => composing = false;
        window.PrimaryButtonClick += (_, e) =>
        {
            if (busy || composing || Refresh() || Chosen() == null) e.Cancel = true;
        };
        window.PreviewKeyDown += async (_, e) =>
        {
            if (e.Handled || Down(VirtualKey.Shift) || Down(VirtualKey.Menu) ||
                Down(VirtualKey.LeftWindows) || Down(VirtualKey.RightWindows)) return;
            if (composing) return;
            if (e.Key == VirtualKey.F && Down(VirtualKey.Control) && filter.Visibility == Visibility.Visible)
            {
                e.Handled = true;
                filter.Focus(FocusState.Keyboard);
                filter.SelectAll();
                return;
            }
            if (!Down(VirtualKey.Control) && HasFocus(filter) && e.Key is VirtualKey.Up or VirtualKey.Down)
            {
                e.Handled = true;
                Refresh();
                if (found.Length > 0)
                {
                    picked = true;
                    rows.SelectedIndex = Math.Clamp(rows.SelectedIndex + (e.Key == VirtualKey.Down ? 1 : -1), 0, found.Length - 1);
                    rows.ScrollIntoView(rows.SelectedItem);
                }
                return;
            }
            Func<Task>? run = (e.Key, Down(VirtualKey.Control)) switch
            {
                (VirtualKey.Enter, false) when HasFocus(rows) || HasFocus(filter) => Leave(accept),
                (VirtualKey.N, true) => Leave(Step.Add),
                (VirtualKey.F2, false) when Chosen() != null => Leave(Step.Edit),
                (VirtualKey.Delete, false) when HasFocus(rows) => Delete,
                (VirtualKey.Z, true) when saved.Deleted > 0 && !HasFocus(filter) => Restore,
                _ => null
            };
            if (run == null) return;
            e.Handled = true;
            if (!busy && !e.KeyStatus.WasKeyDown) await Run(run);
        };
        var content = new Grid { RowSpacing = 8, MinWidth = DialogWidth };
        for (int i = 0; i < 4; i++) content.RowDefinitions.Add(new() { Height = i == 1 ? new(1, GridUnitType.Star) : GridLength.Auto });
        Place(content, filter, 0);
        Place(content, rows, 1);
        Place(content, none, 1);
        Place(content, inserting ? Line(add, edit, delete) : Line(add, delete), 2);
        Place(content, note, 3);
        window.Content = content;
        window.Opened += (_, _) =>
        {
            if (current == null && saved.Items.Length > 0) filter.Focus(FocusState.Programmatic);
            else Refocus(list: true);
        };
        if (saved.Deleted > 0) Say(note, SnippetsDeleted(saved), action: undo);
        Fill(current);

        if (await Show(window) == ContentDialogResult.Primary) step = accept;
        return (step, Chosen(), filter.Text);
    }

    // Until the snippet is saved or given up, its text survives errors, questions and an attempt to close the window.
    private async Task WriteSnippet(SnippetList saved, Account account, SnippetEdit edit)
    {
        TextBox name = Input("Name"), text = Input("Text", lines: true);
        (text.MinHeight, text.MaxHeight) = (96, 360);
        TextBox lastField = name;
        name.GotFocus += (_, _) => lastField = name;
        text.GotFocus += (_, _) => lastField = text;
        var note = DialogNote();
        void Put() => (name.Text, text.Text) = (edit.Name, edit.Text);
        void Take() => (edit.Name, edit.Text) = (name.Text, text.Text);
        var clean = Action("Remove hidden characters", Do(() =>
        {
            Take();
            edit.RemoveHidden();
            var changed = name.Text != edit.Name ? name : text;
            Put();
            Say(note, "");
            changed.Focus(FocusState.Programmatic);
        }), quiet: true);
        ToolTipService.SetToolTip(clean, "Remove hidden characters from the name and text");

        var form = new ContentDialog
        {
            Title = edit.Original == null ? "New snippet" : "Edit snippet", PrimaryButtonText = "Save", CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Primary
        };
        // Keep the selection across the separate discard prompt, even if the dialog initially focuses Name.
        (TextBox Field, int Start, int Length)? resume = null;
        form.Opened += (_, _) =>
        {
            if (resume is { } cursor)
            {
                cursor.Field.Focus(FocusState.Programmatic);
                cursor.Field.Select(cursor.Start, cursor.Length);
            }
            else name.Focus(FocusState.Programmatic);
        };
        Accept(form, async () =>
        {
            // The fields hold still meanwhile, so what is saved is what is shown.
            name.IsReadOnly = text.IsReadOnly = true;
            try
            {
                Take();
                await saved.Save(edit);
            }
            finally { name.IsReadOnly = text.IsReadOnly = false; }
        }, problem =>
        {
            var code = (problem as MailException)?.Code;
            Say(note, Explain(problem), InfoBarSeverity.Error, code == "snippetHidden" ? clean : null);
            if (code is "snippetChanged" or "snippetGone")
            {
                form.Title = "New snippet";
                form.PrimaryButtonText = "Save as new";
            }
            Control target = code switch
            {
                "snippetName" or "snippetTaken" or "snippetChanged" or "snippetGone" => name,
                "snippetText" => text,
                "snippetHidden" => clean,
                _ => lastField
            };
            form.DispatcherQueue.TryEnqueue(() =>
            {
                if (dialog != form) return;
                note.UpdateLayout();
                if (!target.Focus(FocusState.Programmatic)) lastField.Focus(FocusState.Programmatic);
            });
        });
        var content = new Grid { RowSpacing = 12, MinWidth = DialogWidth };
        for (int i = 0; i < 4; i++) content.RowDefinitions.Add(new() { Height = i == 2 ? new(1, GridUnitType.Star) : GridLength.Auto });
        Place(content, Theme.Text(account.Email, Theme.Secondary), 0);
        Place(content, name, 1);
        Place(content, text, 2);
        Place(content, note, 3);
        form.Content = content;
        Put();

        unsavedSnippet = () =>
        {
            Take();
            if (edit.Changed) Say(note, "Save or cancel this snippet before you close Spoke.", InfoBarSeverity.Warning);
            return edit.Changed;
        };
        try
        {
            while (!closing && dialog == null)
            {
                if (await Show(form) == ContentDialogResult.Primary) return;
                Take();
                resume = (lastField, lastField.SelectionStart, lastField.SelectionLength);
                if (!edit.Changed || await Ask("Discard changes?", "What you wrote in this snippet isn’t saved.",
                    "Discard changes", "Keep editing", safe: false)) return;
            }
        }
        finally { unsavedSnippet = null; }
    }

    private static string SnippetsDeleted(SnippetList saved) => saved.Deleted == 1 ? "Snippet deleted." : $"{saved.Deleted} snippets deleted.";

    // Deleting asks nothing, because it can be taken back in the dialog and also after it is closed.
    private void OfferSnippets(SnippetList saved)
    {
        if (saved.Deleted == 0) return;
        Offer(SnippetsDeleted(saved), async () =>
        {
            try { while (saved.Deleted > 0) await saved.Undo(); }
            // One whose name is in use again stays on offer until that is settled.
            catch (MailException) { OfferSnippets(saved); throw; }
        });
    }

    // Messages inside a dialog.
    private static InfoBar DialogNote() => new() { IsOpen = false, IsClosable = false };
}
