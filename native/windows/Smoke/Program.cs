using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using Spoke;
using Spoke.Smoke;

var tests = ContractTests.All.Concat(ServerTests.All).Concat(RuleTests.All).Concat(EndpointTests.All).Concat(TrackingTests.All).Concat(OpenActivityTests.All)
    .Concat(WritingTests.All).Concat(BodyTests.All).Concat(PictureTests.All).Concat(MessageLinksTests.All).Concat(ReaderPreparationTests.All).Concat(SearchMatchTests.All).Concat(AddressTests.All).Concat(HandoffTests.All)
    .Concat(ChatGptTests.All).Concat(DeviceModelTests.All).Concat(ReminderAlertTests.All).Concat(ChangeTests.All).Concat(DraftSessionTests.All)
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
tests.Add(("canceled message load while syncing", MessageLoadTests.CanceledWhileWaiting));
tests.Add(("contact history", ContactTests.Run));
tests.Add(("command palette aliases", PaletteTests.Run));
tests.Add(("mail keyboard shortcuts", MailShortcutTests.Run));
tests.Add(("go to folder shortcuts and cancellation", MailShortcutTests.Destinations));
tests.Add(("Enter, reply all and navigation after Ctrl+Space", MailShortcutTests.Context));
tests.Add(("Done folder and archive wire identity", DoneTests.Run));
tests.Add(("empty Inbox coverage", InboxEmptyStateTests.Run));
tests.Add(("sidebar preferences", SidebarLayoutTests.Run));
tests.AddRange(ReaderVisitTests.All);
tests.Add(("unread inbox counts", InboxCountsTests.Run));
tests.Add(("follow-ups across mailboxes", FollowUpTests.Page));
tests.Add(("follow-up edit and undo requests", FollowUpTests.Edits));
tests.Add(("stale follow-up edits", FollowUpTests.Stale));
tests.AddRange(SendUndoTests.All);
int skipped = 0;
if (args is [var path] && path != "--contract-only")
{
    var library = Path.GetFullPath(path);
    NativeLibrary.SetDllImportResolver(typeof(Mail).Assembly, (name, _, _) => name == "spoke" ? NativeLibrary.Load(library) : 0);
    tests.AddRange(LibraryTests.All);
    var engine = File.ReadAllBytes(library);
    foreach (var (name, op, run) in LibraryTests.Newer.Append(HandoffTests.Newer).Append(DeviceModelTests.Newer).Append(ReminderAlertTests.Newer).Append(PictureTests.Newer).Concat(SendUndoTests.Newer))
        if (engine.AsSpan().IndexOf(Encoding.ASCII.GetBytes(op)) >= 0) tests.Add((name, run));
        else
        {
            skipped++;
            Console.WriteLine($"NOT RUN {name}: this engine does not know {op}. Build it from the current source.");
        }
}
else if (args is not ["--contract-only"])
{
    Console.Error.WriteLine("Supply the native Spoke library or --contract-only.");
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
Console.WriteLine($"{tests.Count - failed} of {tests.Count} passed in {started.Elapsed.TotalSeconds:0.0} s." + (skipped > 0 ? $" {skipped} not run." : ""));
return failed == 0 ? 0 : 1;
