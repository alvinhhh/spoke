namespace Spoke;

public static class DraftExit
{
    // The editor can still receive input while its tracking choices are being stored.
    // Stop if another action takes over the composer, even if the last write succeeded.
    public static async Task<bool> FlushForClose(this DraftSession session, Func<bool> current)
    {
        while (current())
        {
            await session.Flush();
            if (!current()) return false;
            await session.Tracking.Flush();
            if (!current()) return false;
            session.Capture();
            if (!session.Dirty && !session.Tracking.Unsaved) return current();
        }
        return false;
    }
}
