using System.Diagnostics;
using System.Runtime.InteropServices;
using Spoke;
using Spoke.Smoke;

if (args is ["--package", var folder, var tested]) return PackageCheck.Run(Path.GetFullPath(folder), Path.GetFullPath(tested));

var tests = ContractTests.All.ToList();
if (args is [var path] && path != "--contract-only")
{
    var library = Path.GetFullPath(path);
    NativeLibrary.SetDllImportResolver(typeof(Mail).Assembly, (name, _, _) => name == "spoke" ? NativeLibrary.Load(library) : 0);
    tests.AddRange(LibraryTests.All);
}
else if (args is not ["--contract-only"])
{
    Console.Error.WriteLine("Supply the native Spoke library, --contract-only, or --package <folder> <tested spoke.dll>.");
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
Console.WriteLine($"{tests.Count - failed} of {tests.Count} passed in {started.Elapsed.TotalSeconds:0.0} s.");
return failed == 0 ? 0 : 1;
