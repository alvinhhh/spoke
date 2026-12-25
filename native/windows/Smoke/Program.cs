using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using Spoke;
using Spoke.Smoke;

var tests = ContractTests.All.Concat(ServerTests.All).Concat(RuleTests.All).Concat(EndpointTests.All).Concat(TrackingTests.All)
    .Concat(WritingTests.All).Concat(BodyTests.All).Concat(AddressTests.All).Concat(HandoffTests.All)
    .Concat(ChatGptTests.All).Concat(DeviceModelTests.All).Concat(ReminderAlertTests.All).ToList();
int skipped = 0;
if (args is [var path] && path != "--contract-only")
{
    var library = Path.GetFullPath(path);
    NativeLibrary.SetDllImportResolver(typeof(Mail).Assembly, (name, _, _) => name == "spoke" ? NativeLibrary.Load(library) : 0);
    tests.AddRange(LibraryTests.All);
    var engine = File.ReadAllBytes(library);
    foreach (var (name, op, run) in LibraryTests.Newer.Append(HandoffTests.Newer).Append(DeviceModelTests.Newer).Append(ReminderAlertTests.Newer))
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

// Every test has its own thread, dispatcher and temporary folder. Two of them wait for real send times, so none runs alone.
int failed = 0;
var started = Stopwatch.StartNew();
await Task.WhenAll(tests.Select(test => Task.Factory.StartNew(() =>
{
    try { Dispatcher.Run(() => test.Run().WaitAsync(TimeSpan.FromSeconds(90))); }
    catch (Exception e)
    {
        Interlocked.Increment(ref failed);
        Console.Error.WriteLine($"FAILED  {test.Name}: {e.GetType().Name}: {e.Message}");
        return;
    }
    Console.WriteLine("Passed  " + test.Name);
}, TaskCreationOptions.LongRunning)));
Console.WriteLine($"{tests.Count - failed} of {tests.Count} passed in {started.Elapsed.TotalSeconds:0.0} s." + (skipped > 0 ? $" {skipped} not run." : ""));
return failed == 0 ? 0 : 1;
