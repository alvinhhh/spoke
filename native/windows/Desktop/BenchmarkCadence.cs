#if SPOKE_BENCHMARK
namespace Spoke.Desktop;

internal static class BenchmarkCadence
{
    private const long Millisecond = 1_000_000, Interval = 8 * Millisecond;
    private const int Retries = 16;

    // Aim for two reads per 60 Hz frame initially. Slow copies already provide pacing.
    // A coarse timer can oversleep. Never catch up in a burst or spin to meet a deadline.
    // Null returns the rest of the trial to DwmFlush.
    public static int? PassiveDelayMs(int copies, long firstStart, long lastStart, long now)
    {
        if (copies > Retries || now - firstStart >= Retries * Interval) return null;
        long remaining = Interval - (now - lastStart);
        return remaining <= 0 ? 0 : (int)((remaining + Millisecond - 1) / Millisecond);
    }
}
#endif
