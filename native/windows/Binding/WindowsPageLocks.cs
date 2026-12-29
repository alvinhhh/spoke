using System.Runtime.InteropServices;

namespace Spoke;

internal static class WindowsPageLocks
{
    [DllImport("kernel32.dll")]
    private static extern nint GetCurrentProcess();
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool GetProcessWorkingSetSizeEx(nint process, out nuint minimum,
        out nuint maximum, out uint flags);
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool SetProcessWorkingSetSizeEx(nint process, nuint minimum,
        nuint maximum, uint flags);

    // VirtualLock's quota comes from the process minimum (normally just 50 pages).
    // Each SQLCipher connection has its own key and page buffers. Ask once for
    // room for concurrent readers and writers, without imposing a hard minimum.
    internal static (nuint Minimum, nuint Maximum)? Request(nuint minimum, nuint maximum, uint flags)
    {
        const nuint budget = 4 * 1024 * 1024;
        const uint hardMinimum = 1, hardMaximum = 4;
        if (minimum >= budget || (flags & (hardMinimum | hardMaximum)) != 0) return null;
        return (budget, nuint.Max(maximum, budget));
    }

    internal static (nuint Minimum, nuint Maximum, uint Flags)? Current() =>
        GetProcessWorkingSetSizeEx(GetCurrentProcess(), out var minimum, out var maximum, out var flags)
            ? (minimum, maximum, flags) : null;

    internal static int Prepare()
    {
        // Job policy may deny this request. SQLCipher still attempts to lock
        // its buffers and reports failures independently of disk encryption.
        if (Current() is not { } limits) return Marshal.GetLastPInvokeError();
        if (Request(limits.Minimum, limits.Maximum, limits.Flags) is not { } size) return 0;
        return SetProcessWorkingSetSizeEx(GetCurrentProcess(), size.Minimum, size.Maximum, limits.Flags)
            ? 0 : Marshal.GetLastPInvokeError();
    }
}
