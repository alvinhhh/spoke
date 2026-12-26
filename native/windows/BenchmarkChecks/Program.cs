using Spoke.Desktop;

Spoke.BenchmarkChecks.Run();

const long ms = 1_000_000, first = 5_000 * ms;
static void CheckDelay(int copies, long last, long now, int? expected)
{
    int? delay = BenchmarkCadence.PassiveDelayMs(copies, first, first + last, first + now);
    if (delay != expected) throw new System.InvalidOperationException($"Unexpected pacing after copy {copies} at {now} ns.");
}

CheckDelay(1, 0, 2 * ms, 6);
CheckDelay(1, 0, 8 * ms - 1, 1);
CheckDelay(1, 0, 8 * ms, 0);
CheckDelay(1, 0, 45 * ms, 0);
CheckDelay(2, 45 * ms, 47 * ms, 6);
CheckDelay(3, 100 * ms, 128 * ms, null);
CheckDelay(16, 120 * ms, 121 * ms, 7);
CheckDelay(17, 120 * ms, 121 * ms, null);
