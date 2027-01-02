using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using Spoke;
using Spoke.Smoke;

static void UseLibrary(string library) =>
    NativeLibrary.SetDllImportResolver(typeof(Mail).Assembly, (name, _, _) => name == "spoke" ? NativeLibrary.Load(library) : 0);

if (args is ["--crash-writer", var nativePath, var folder] && Console.IsInputRedirected && Console.IsOutputRedirected)
{
    UseLibrary(nativePath);
    try { await CrashRecoveryTests.Write(folder); }
    catch (Exception e) { Console.Error.WriteLine(e); }
    return 1;
}

var tests = ContractTests.All.Concat(ServerTests.All).Concat(RuleTests.All).Concat(EndpointTests.All).Concat(TrackingTests.All).Concat(OpenActivityTests.All)
    .Concat(WritingTests.All).Concat(BodyTests.All).Concat(MessageSourceTests.All).Concat(PictureTests.All).Concat(MessageLinksTests.All).Concat(ReaderPreparationTests.All).Concat(SearchMatchTests.All).Concat(AddressTests.All).Concat(HandoffTests.All)
    .Concat(ChatGptTests.All).Concat(PlanTests.All).Concat(DeviceModelTests.All).Concat(ReminderAlertTests.All).Concat(ChangeTests.All).Concat(DraftSessionTests.All)
    .Concat(PairingTests.All).Concat(PairingSessionTests.All).Concat(SenderTests.All).ToList();
tests.Add(("conversation pages of a reply", ReplyConversationTests.Pages));
tests.Add(("refused conversation pages", ReplyConversationTests.Refused));
tests.Add(("canceled conversation page", ReplyConversationTests.Stopped));
tests.Add(("online search pages", ProviderSearchTests.Pages));
tests.Add(("search with one unreadable sign-in", ProviderSearchTests.ProtectedSignIn));
tests.Add(("online search retry and cancellation", ProviderSearchTests.RetryAndCancel));
tests.Add(("thread response decoding", ThreadDecodeTests.Responses));
tests.Add(("load one message", MessageLoadTests.Requests));
tests.Add(("message load refusals", MessageLoadTests.Refused));
tests.Add(("message loads during account sync", MessageLoadTests.AccountPulls));
tests.Add(("message load at the mailbox pull limit", MessageLoadTests.PullLimit));
tests.Add(("canceled message load while syncing", MessageLoadTests.CanceledWhileWaiting));
tests.Add(("contact history", ContactTests.Run));
tests.Add(("command palette aliases", PaletteTests.Run));
tests.Add(("mail keyboard shortcuts", MailShortcutTests.Run));
tests.Add(("go to folder shortcuts and cancellation", MailShortcutTests.Destinations));
tests.Add(("Enter, reply all and navigation after Ctrl+Space", MailShortcutTests.Context));
tests.Add(("Done folder and archive wire identity", DoneTests.Run));
tests.Add(("empty Inbox coverage", InboxEmptyStateTests.Run));
tests.Add(("Inbox refresh on launch and activation", SyncScheduleTests.Run));
tests.Add(("offline Microsoft component terms", MicrosoftTermsTests.Run));
tests.Add(("verified update and side-by-side portable installation", UpdateTests.Run));
tests.Add(("sidebar preferences", SidebarLayoutTests.Run));
tests.AddRange(ReaderVisitTests.All);
tests.AddRange(FormattedBodyTests.All);
tests.AddRange(SummaryTests.All);
tests.Add(("unread inbox counts", InboxCountsTests.Run));
tests.Add(("follow-ups across mailboxes", FollowUpTests.Page));
tests.Add(("follow-up edit and undo requests", FollowUpTests.Edits));
tests.Add(("stale follow-up edits", FollowUpTests.Stale));
tests.AddRange(SendUndoTests.All);
tests.AddRange(SeparateSendTests.All);
if (args is ["--upgrade-from", var previousHost, var previousEngine, var currentEngine])
{
    static byte[] Digest(string file)
    {
        using var stream = File.OpenRead(file);
        return SHA256.HashData(stream);
    }

    var writer = Path.GetFullPath(previousHost);
    var before = Path.GetFullPath(previousEngine);
    var after = Path.GetFullPath(currentEngine);
    if (!File.Exists(writer) || !File.Exists(before) || !File.Exists(after) ||
        Digest(before).SequenceEqual(Digest(after)))
    {
        Console.Error.WriteLine("Supply the previous smoke executable and two distinct engine libraries.");
        return 2;
    }
    UseLibrary(after);
    tests = [("cached mail, search, draft and scheduled send from a previous build",
        () => CrashRecoveryTests.Run(before, writer))];
}
else if (args is [var path] && path is not ("--contract-only" or "--upgrade-from"))
{
    var library = Path.GetFullPath(path);
    UseLibrary(library);
    tests.AddRange(LibraryTests.All);
    tests.Add(("offline changelog", UpdateTests.History));
    tests.Add(("offline draft and scheduled send after abrupt termination", () => CrashRecoveryTests.Run(library)));
}
else if (args is not ["--contract-only"])
{
    Console.Error.WriteLine("Supply a native library, --contract-only, or --upgrade-from OLD_HOST OLD_LIBRARY NEW_LIBRARY.");
    return 2;
}

// Each test has a dedicated dispatcher. Several scripts hold a worker inside the engine until a second
// worker signals it. Limit simultaneous tests and leave room for those signals even on small runners.
const int parallelism = 6;
ThreadPool.GetMinThreads(out int workers, out int ports);
ThreadPool.SetMinThreads(Math.Max(workers, parallelism * 2), ports);
int failed = 0;
var started = Stopwatch.StartNew();
await Parallel.ForEachAsync(tests, new ParallelOptions { MaxDegreeOfParallelism = parallelism },
    async (test, _) => await Task.Factory.StartNew(() => Run(test), TaskCreationOptions.LongRunning));
void Run((string Name, Func<Task> Run) test)
{
    try { Dispatcher.Run(() => test.Run().WaitAsync(TimeSpan.FromSeconds(90))); }
    catch (Exception e)
    {
        Interlocked.Increment(ref failed);
        Console.Error.WriteLine($"FAILED  {test.Name}: {e.GetType().Name}: {e.Message}");
        return;
    }
    Console.WriteLine("Passed  " + test.Name);
}
Console.WriteLine($"{tests.Count - failed} of {tests.Count} passed in {started.Elapsed.TotalSeconds:0.0} s.");
return failed == 0 ? 0 : 1;
