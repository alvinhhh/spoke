using Microsoft.UI.Dispatching;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private const int FollowUpUndoSeconds = 30;
    private const string FollowUpAnswered = "A reply arrived. The reminder is no longer active.";

    // Time can move the first upcoming row into Due without changing any mail.
    private bool FollowUpBecameDue => place.Kind == Kind.Reminders && Query == "" &&
        days.LastOrDefault()?.FirstOrDefault() is { Heading: "Upcoming", Source: Row { FollowUp: { } next } } && next.Due <= Now;

    // The Reminders list already groups due follow-ups first. Stay in the open
    // store and enter the list directly, without asking a draft to close.
    private Task OpenReminders(string account)
    {
        if (!accounts.Any(a => a.Id == account)) return Task.CompletedTask;
        chosen = account;
        ForgetOtherAccountUndo(chosen);
        Select(Places.First(p => p.Kind == Kind.Reminders));
        var loading = Load(reset: true, focus: true);
        Raise();
        return loading;
    }

    private readonly QuerySlot followUpReads = new();
    private sealed record ReaderFollowUps(Mail Store, ThreadKey Key, FollowUp[] Items);
    private ReaderFollowUps? readerFollowUps;

    private bool ReadingThread(Mail store, ThreadKey key, bool completingEdit = false) =>
        (!closing || completingEdit) && store == mail && composer == null && shown?.Thread == key &&
        reader.Children.FirstOrDefault() is StackPanel { Tag: ReaderHeading heading } && heading.Thread == key &&
        Scope.Any(a => a.Id == key.AccountId);

    // Run after the message has opened. Rapid navigation can supersede this
    // request before it reaches the local store.
    private void QueueReaderFollowUps(ThreadKey key)
    {
        followUpReads.Cancel();
        if (shown?.Source is not Row row || row.Key != key || row.FollowUp is { Count: 1 })
        {
            readerFollowUps = null;
            return;
        }
        var store = mail;
        var source = followUpReads.Start();
        bool Current() => followUpReads.Active(source) && ReadingThread(store, key);
        if (!DispatcherQueue.TryEnqueue(DispatcherQueuePriority.Low, async () =>
        {
            try
            {
                if (!Current()) return;
                var items = await store.FollowUps(key, source.Token);
                if (!Current()) return;
                readerFollowUps = items.Length == 0 ? null : new(store, key, items);
                if (readerFollowUps != null || readerReminders.Visibility == Visibility.Visible)
                    UpdateReminderMenu(Targets);
            }
            catch (Exception) when (!Current()) { }
            catch (Exception)
            {
                readerFollowUps = null;
                UpdateReminderMenu(Targets);
                Notify("Couldn’t load reminders. Press F5 to try again.", InfoBarSeverity.Error);
            }
            finally { followUpReads.Finish(source); }
        })) followUpReads.Finish(source);
    }

    private bool ShowReminderMenu(Entry[] targets, ReaderFollowUps reminders) =>
        (panes || detail) && targets is [{ Thread: ThreadKey key, Source: Row row }] &&
        key == reminders.Key && row.Key == key && row.FollowUp is not { Count: 1 } &&
        ReadingThread(reminders.Store, key);

    private void UpdateReminderMenu(Entry[] targets)
    {
        bool visible = readerFollowUps is { } reminders && ShowReminderMenu(targets, reminders);
        if (readerReminders.Visibility != Shown(visible)) readerReminders.Visibility = Shown(visible);
        if (visible) Relabel(readerReminders, $"Reminders ({readerFollowUps!.Items.Length})");
    }

    private AppBarButton ReminderMenu()
    {
        var flyout = new MenuFlyout();
        flyout.Opening += (_, _) =>
        {
            flyout.Items.Clear();
            var targets = Targets;
            if (readerFollowUps is not { } reminders || !ShowReminderMenu(targets, reminders)) return;
            var check = CheckSelection(targets);
            var row = (Row)targets[0].Source;
            foreach (var reminder in reminders.Items)
            {
                // Freeze the exact draft and revision even across the time picker.
                Task Edit(long? due)
                {
                    if (!check()) return Task.CompletedTask;
                    if (readerFollowUps is not { } current || current.Store != reminders.Store || current.Key != reminders.Key ||
                        !ShowReminderMenu(Targets, current) || !current.Items.Contains(reminder))
                    {
                        Notify("Reminders changed. Choose the reminder again.");
                        return Task.CompletedTask;
                    }
                    return EditFollowUp(row with { FollowUp = reminder }, due);
                }
                string title = $"{reminder.To} · {reminder.Timing(Now, When(reminder.Due))}";
                if (flyout.Items.Count > 0) flyout.Items.Add(new MenuFlyoutSeparator());
                flyout.Items.Add(new MenuFlyoutItem { Text = title, IsEnabled = false });
                var stop = Choice(FollowUp.StopLabel, () => Edit(null));
                var later = Submenu("Later", LaterChoices(Choice, Edit));
                AutomationProperties.SetName(stop, $"{FollowUp.StopLabel} · {title}");
                AutomationProperties.SetName(later, $"Later · {title}");
                flyout.Items.Add(stop);
                flyout.Items.Add(later);
            }
        };
        flyout.Closed += (_, _) => flyout.Items.Clear();
        return new() { Label = "Reminders", Icon = Theme.Icon("\uE7ED"), Flyout = flyout, Visibility = Visibility.Collapsed };
    }

    private Task StopFollowUp() => EditFollowUp(null);
    private Task FollowUpInOneHour() => EditFollowUp(Now + 3600);
    private Task FollowUpTomorrow() => EditFollowUp(TomorrowMorning());
    private static long TomorrowMorning() => new DateTimeOffset(DateTime.Today.AddDays(1).AddHours(9)).ToUnixTimeSeconds();

    private MenuFlyoutItem[] LaterChoices(MenuChoice item) => LaterChoices(item, EditFollowUp);

    private MenuFlyoutItem[] LaterChoices(MenuChoice item, Func<long?, Task> edit) =>
    [
        item("In one hour", () => edit(Now + 3600)),
        item("Tomorrow at 9 AM", () => edit(TomorrowMorning())),
        item("Choose a time…", () => ChooseFollowUpTime(edit))
    ];

    private Task ChooseFollowUpTime() => ChooseFollowUpTime(EditFollowUp);

    private async Task ChooseFollowUpTime(Func<long?, Task> edit)
    {
        var check = CheckSelection(Targets);
        if (await ChooseTime("Remind me at") is long at && check()) await edit(at);
    }

    private Task EditFollowUp(long? due) => Targets is [{ Source: Row { FollowUp: not null } row }]
        ? EditFollowUp(row, due) : Task.CompletedTask;

    private async Task EditFollowUp(Row row, long? due)
    {
        if (acting || closing || Conversation != row.Key || !Scope.Any(a => a.Id == row.AccountId)) return;
        var store = mail;
        var key = row.Key;
        long selection = results.SelectionVersion;
        acting = true;
        try
        {
            FollowUpResult result;
            try { result = await store.EditFollowUp(row, due); }
            catch (Exception e) when (!closing && store == mail)
            {
                string issue = FollowUpIssue(e) + await RefreshFollowUps(store, key);
                if (!closing && store == mail) Notify(issue, InfoBarSeverity.Error);
                return;
            }
            if (closing || store != mail) return;
            long until = Now + FollowUpUndoSeconds;
            string message = result.State switch
            {
                "answered" => FollowUpAnswered,
                "dismissed" => "Reminder stopped.",
                _ => due is long at ? $"Reminder set for {When(at)}." : "Reminder updated."
            };
            bool remains = result.State == "active" || row.FollowUp is { Count: > 1 } ||
                readerFollowUps is { Items.Length: > 1 } current && current.Key == key;
            string refresh = await RefreshFollowUps(store, key, remains ? results.RestoreSelection(selection, [key]) : null);
            if (closing || store != mail || (chosen != null && chosen != key.AccountId)) return;
            if (result.State == "answered" || string.IsNullOrWhiteSpace(result.Receipt) || Now >= until)
            {
                Notify(message + refresh);
                return;
            }

            string? retry = null;
            string completion = Undone;
            string receipt = result.Receipt;
            Offer(message + refresh, async () =>
            {
                if (store != mail) throw new MailException("wrongAccount");
                retry = null;
                FollowUpResult restored;
                try { restored = await store.UndoFollowUp(key, receipt); }
                catch (Exception e) when (!closing && store == mail)
                {
                    await RefreshFollowUps(store, key);
                    if (StaleFollowUp(e)) throw new MailException("conflict");
                    if (Now < until) retry = "Couldn’t undo the reminder change.";
                    throw;
                }
                completion = (restored.State == "answered" ? FollowUpAnswered : Undone) +
                    await RefreshFollowUps(store, key, restored.State == "active" ? results.RestoreSelection(selection, [key]) : null);
            }, until, () => completion, () => retry, FollowUpUndoSeconds, account: key.AccountId);
        }
        finally
        {
            acting = false;
            UpdateCommands();
        }
    }

    private static bool StaleFollowUp(Exception e) => e is MailException { Code: "conflict" or "changed" or "unavailable" };

    private static string FollowUpIssue(Exception e) => StaleFollowUp(e)
        ? "The reminder changed. Check Follow-ups before trying again."
        : "Couldn’t update the reminder. " + Explain(e);

    // A failed list read must not discard an Undo receipt for a completed write.
    private async Task<string> RefreshFollowUps(Mail store, ThreadKey key, ThreadKey[]? restore = null)
    {
        if (closing || store != mail) return "";
        CheckAlerts();
        InvalidateContactContext();
        if (ReadingThread(store, key))
        {
            followUpReads.Cancel();
            readerFollowUps = null;
            UpdateReminderMenu(Targets);
        }
        string issue = "";
        if (place.Kind == Kind.Reminders && Query == "")
        {
            try { await Load(restore: restore); }
            catch (Exception) { issue = " Press F5 to reload reminders."; }
        }
        // A later deadline can change without changing the list's first reminder.
        if (ReadingThread(store, key)) QueueReaderFollowUps(key);
        return issue;
    }
}
