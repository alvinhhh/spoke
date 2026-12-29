namespace Spoke;

public static class DraftExit
{
    // The editor can still receive input while its tracking choices are being stored.
    // Stop if another action takes over the composer, even if the last write succeeded.
    public static async Task<bool> FlushForClose(this DraftSession session, Func<bool> current, Task<AddedFiles>? files = null)
    {
        // An attachment can finish while the window waits for other writes. Keep the
        // editor open on failure even though the session is no longer reading files.
        if (files != null && (!files.IsCompletedSuccessfully || files.Result is not { Missing.Length: 0, Failure: null })) return false;
        // A draft that closed now would lose the files that are still being read.
        bool Here() => !session.Attaching && current();
        while (Here())
        {
            await session.Flush();
            if (!Here()) return false;
            await session.Tracking.Flush();
            if (!Here()) return false;
            session.Capture();
            if (!session.Dirty && !session.Tracking.Unsaved) return Here();
        }
        return false;
    }
}
