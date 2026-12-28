namespace Spoke;

internal sealed class RowDoneClicks
{
    internal readonly record struct Press(ulong Microseconds, double X, double Y);
    private Press? last;

    // Windows gives the full size of a rectangle centered on the first press.
    // Only a validated click starts a new interval.
    internal bool Accept(Press press, uint milliseconds, int width, int height)
    {
        if (last is Press first && press.Microseconds >= first.Microseconds &&
            press.Microseconds - first.Microseconds <= milliseconds * 1000UL &&
            2 * Math.Abs(press.X - first.X) <= width && 2 * Math.Abs(press.Y - first.Y) <= height)
            return false;
        last = press;
        return true;
    }
}
