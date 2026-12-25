using System.Runtime.InteropServices;
using Microsoft.UI.Xaml;

namespace Spoke.Desktop;

// A locked PC can still have an active application window. Watch this window
// only while pairing, on the thread that owns it. Keep the native callback
// alive independently of the panel, even if detaching the subclass fails.
internal sealed class PairingWindow(Window window, Action stop) : IDisposable
{
    [ThreadStatic] private static Dictionary<nint, Action>? listeners;
    private static readonly Procedure OnMessage = Message;
    private nint handle;

    internal bool Watch()
    {
        if (handle != 0) return true;
        var hwnd = WinRT.Interop.WindowNative.GetWindowHandle(window);
        listeners ??= [];
        if (hwnd == 0 || listeners.ContainsKey(hwnd) || !WTSRegisterSessionNotification(hwnd, 0)) return false;
        if (!SetWindowSubclass(hwnd, OnMessage, 1, 0))
        {
            WTSUnRegisterSessionNotification(hwnd);
            return false;
        }
        listeners.Add(hwnd, stop);
        handle = hwnd;
        return true;
    }

    public void Dispose()
    {
        if (handle == 0) return;
        listeners?.Remove(handle);
        RemoveWindowSubclass(handle, OnMessage, 1);
        WTSUnRegisterSessionNotification(handle);
        handle = 0;
    }

    private static nint Message(nint hwnd, uint message, nuint value, nint parameter, nuint id, nuint data)
    {
        const uint sessionChanged = 0x02B1, powerBroadcast = 0x0218;
        const nuint suspending = 4;
        // Lock, logoff and disconnect all end the user's control of the panel.
        if ((message == sessionChanged || (message == powerBroadcast && value == suspending)) &&
            listeners != null && listeners.TryGetValue(hwnd, out var end))
        {
            try { end(); }
            catch (Exception) { } // Exceptions must not cross a native window callback.
        }
        return DefSubclassProc(hwnd, message, value, parameter);
    }

    private delegate nint Procedure(nint hwnd, uint message, nuint value, nint parameter, nuint id, nuint data);

    [DllImport("wtsapi32.dll", ExactSpelling = true)]
    private static extern bool WTSRegisterSessionNotification(nint hwnd, uint flags);
    [DllImport("wtsapi32.dll", ExactSpelling = true)]
    private static extern bool WTSUnRegisterSessionNotification(nint hwnd);
    [DllImport("comctl32.dll", ExactSpelling = true)]
    private static extern bool SetWindowSubclass(nint hwnd, Procedure callback, nuint id, nuint data);
    [DllImport("comctl32.dll", ExactSpelling = true)]
    private static extern bool RemoveWindowSubclass(nint hwnd, Procedure callback, nuint id);
    [DllImport("comctl32.dll", ExactSpelling = true)]
    private static extern nint DefSubclassProc(nint hwnd, uint message, nuint value, nint parameter);
}
