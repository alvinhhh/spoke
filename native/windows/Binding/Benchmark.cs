#if SPOKE_BENCHMARK
using System.Diagnostics;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace Spoke;

// Only in the benchmark build, which opens nothing but synthetic mail. See docs/windows-benchmark.md.
public static class BenchmarkClock
{
    // Nanoseconds of the performance counter. It is the same for every process, so the script that starts the app can read it too.
    public static long At(long ticks) => (long)((UInt128)(ulong)ticks * 1_000_000_000UL / (ulong)Stopwatch.Frequency);
    public static long Now => At(Stopwatch.GetTimestamp());
}

// The body is prepared as part of a thread read, after decoding and before WinUI builds the controls.
public sealed record BenchmarkReader(long StartedNs, long PreparedNs, long ApplyingNs);

// One finished engine call and when each of its steps ended. Data is the very object the app got, which tells whose rows are on screen.
public sealed class BenchmarkCall
{
    private static readonly Lock Gate = new();
    private static List<BenchmarkCall> finished = [];
    private string json = "{}";
    private string? op;

    public long Issued { get; } = BenchmarkClock.Now;
    public long Started { get; private set; }
    public long Encoded { get; private set; }
    public long Returned { get; private set; }
    public long Decoded { get; private set; }
    // How long the engine itself took, by its own account. Negative if it did not say.
    public long Engine { get; private set; } = -1;
    public long CommandWait { get; private set; } = -1;
    public object? Data { get; private set; }
    public BenchmarkReader? Reader { get; private set; }

    internal void PreparedReader(long started) => Reader = new(started, BenchmarkClock.Now, 0);

    // A refresh of the same thread can overtake its first read. Attribute only
    // the exact array handed to the reader, even if the text is identical.
    public static void ApplyingReader(Message[] items)
    {
        long applying = BenchmarkClock.Now;
        lock (Gate)
        {
            var call = finished.FindLast(c => ReferenceEquals(c.Data, items));
            if (call?.Reader is { ApplyingNs: 0 } reader)
                call.Reader = reader with { ApplyingNs = applying };
        }
    }

    public string Op => op ??= Request.TryGetProperty("op", out var name) ? name.GetString() ?? "" : "";
    public int? Limit => Request.TryGetProperty("limit", out var limit) ? limit.GetInt32() : null;
    private JsonElement Request => JsonSerializer.Deserialize<JsonElement>(json);

    internal void Start() => Started = BenchmarkClock.Now;
    internal void Encode(string request) => (Encoded, json) = (BenchmarkClock.Now, request);
    internal void Return() => Returned = BenchmarkClock.Now;
    internal T Finish<T>(T data, string reply)
    {
        Decoded = BenchmarkClock.Now;
        Engine = Duration(reply, "\"engineNs\":");
        CommandWait = Duration(reply, "\"commandWaitNs\":");
        Data = data;
        lock (Gate) finished.Add(this);
        return data;
    }

    private static long Duration(string reply, string field)
    {
        int at = reply.LastIndexOf(field, StringComparison.Ordinal);
        if (at < 0) return -1;
        var number = reply.AsSpan(at + field.Length);
        int end = number.IndexOfAnyExceptInRange('0', '9');
        return long.TryParse(end < 0 ? number : number[..end], out long time) ? time : -1;
    }

    // A second read after a sync can contain identical messages, but it did
    // not supply the object on screen when the frame was presented.
    public static BenchmarkCall? ForReader(BenchmarkCall[] calls, Message? newest) =>
        newest == null ? null : calls.SingleOrDefault(c => c.Data is Message[] { Length: > 0 } mail &&
            ReferenceEquals(mail[^1], newest) && c.Op == "thread");

    public static void Clear() { lock (Gate) finished = []; }
    public static BenchmarkCall[] All() { lock (Gate) return [.. finished]; }
}

public sealed record BenchmarkSeed(int Messages, int PageSize, long Anchor, bool DebugAssertions);
// PASSIVE worker outcomes since the previous timing read for this mailbox.
public sealed record BenchmarkMaintenance(
    [property: JsonRequired] ulong Complete,
    [property: JsonRequired] ulong Partial,
    [property: JsonRequired] ulong Busy,
    [property: JsonRequired] ulong Failed,
    [property: JsonRequired] ulong ElapsedNs,
    [property: JsonRequired] ulong MaxNs,
    ulong? ShortTail = null);

public sealed record BenchmarkPageTiming(
    [property: JsonRequired] ulong PrepareNs,
    [property: JsonRequired] ulong TransactionNs,
    [property: JsonRequired] uint? WalFrames,
    [property: JsonRequired] uint? WalCopied,
    [property: JsonRequired] uint? AutomaticAt,
    BenchmarkMaintenance? Maintenance = null);

// Absolute ticks converted to nanoseconds on the same clock as CommitStartNs.
public sealed record BenchmarkLockTiming(
    [property: JsonRequired] long LookupStartNs, [property: JsonRequired] long LookupEndNs,
    [property: JsonRequired] long WriteStartNs, [property: JsonRequired] long BeforeCountStartNs,
    [property: JsonRequired] long BeforeCountEndNs, [property: JsonRequired] long AfterCountStartNs,
    [property: JsonRequired] long AfterCountEndNs, [property: JsonRequired] long WriteEndNs,
    [property: JsonRequired] long StatusStartNs, [property: JsonRequired] long StatusEndNs);

// A page of older mail. The commit times are 0 from an engine that cannot read the performance counter.
public sealed record BenchmarkFill(string AccountId, int Next, int Messages, bool DebugAssertions, long CommitStartNs, long CommitEndNs,
    long WaitNs, long HoldNs, long StartNs = 0, long EndNs = 0, BenchmarkPageTiming? PageTiming = null, BenchmarkLockTiming? LockTiming = null);

public sealed partial class Mail
{
    // Constants, because build.ps1 looks for every call written out in these files and wants a release engine to know it.
    private const string SeedCall = "benchmarkSeed", FillCall = "benchmarkBackfill";

    public Task<BenchmarkSeed> Seed(int perAccount) => Call<BenchmarkSeed>(new { op = SeedCall, perAccount }, lane: refresh);
    // In the lane of sync, where received mail arrives in the ordinary app.
    public Task<BenchmarkFill> Backfill(string accountId) => Call<BenchmarkFill>(new { op = FillCall, accountId }, lane: refresh);
    public bool Idle { get { lock (gate) return pending == 0; } }
}

// The first page of a list, as spoke-bench ids gives it. The digest is FNV-1a over the conversation IDs in order, each with a line feed.
public sealed record BenchmarkPage(string Name, string Query, int Rows, bool More, ulong Digest)
{
    public bool Fits(IReadOnlyCollection<string> threads, bool more) => threads.Count == Rows && more == More && Hash(threads) == Digest;

    public static ulong Hash(IEnumerable<string> threads)
    {
        ulong hash = 0xcbf29ce484222325UL;
        foreach (var id in threads)
            foreach (char c in id + "\n") hash = unchecked((hash ^ c) * 0x100000001b3UL);
        return hash;
    }
}

public static class BenchmarkFixture
{
    public const int PerAccount = 25_000, SmokePerAccount = 400, Fill = 12;
    // The newest five conversations of each account. No action touches them.
    public static readonly string[] Conversations = ["typical", "single", "medium", "long", "longest"];
    public static readonly int[] Lengths = [4, 1, 12, 40, 120];
    public const int Archived = 5;

    public static readonly BenchmarkPage Inbox = new("inbox", "", 50, true, 0xc3eb6dc6095fad86UL);
    public static readonly BenchmarkPage LongInbox = new("inbox", "", 200, true, 0x00ed609b5f235e89UL);
    public static readonly BenchmarkPage PersonalInbox = new("personal", "", 50, true, 0x3f8ad284f7e68e4eUL);
    public static readonly BenchmarkPage Common = new("common", "update", 50, true, 0xf7a16f1319bb86b6UL);

    public static BenchmarkPage[] Searches(bool smoke) => smoke
        ? [new("rare", "zephyrline", 2, false, 0x5fc843c7b488f64eUL), Common]
        :
        [
            new("rare", "zephyrline", 14, false, 0x9bce530d9cab07b2UL), Common,
            new("subject", "subject:renewal", 50, true, 0x3a4b5dfc3d0088c6UL),
            new("filter", "has:attachment", 50, true, 0xb3229b74da300d1eUL),
            new("unique", "obsidianlark", 1, false, 0xcd01b70bcab73c0dUL),
            new("topic", "budget", 50, true, 0xeb5b9f76705fcc3aUL)
        ];

    public static string Thread(string account, int ordinal) => $"{account}-t{ordinal:D6}";

    // Messages are numbered through the conversations from the newest one on, and oldest first within each.
    public static bool Holds(Message[] mail, string account, int ordinal)
    {
        int first = Lengths[..ordinal].Sum();
        return mail.Length == Lengths[ordinal] && mail.Select((m, i) => m.AccountId == account && m.ThreadId == Thread(account, ordinal) &&
            m.Id == $"{account}-m{first + i:D6}").All(same => same);
    }
}

// The two rows expected at the original screen position. Only the first
// top is fixed. The next row can move when the first changes height.
public readonly record struct BenchmarkAnchor((string Account, string Id) First, (string Account, string Id) Second, int Top)
{
    public string? Problem((string Account, string Id) first, (string Account, string Id) second, int top)
    {
        if (first != First || second != Second) return $"expected {First}, {Second}, found {first}, {second}";
        long delta = (long)top - Top;
        return Math.Abs(delta) <= 1 ? null : $"expected top {Top}px, found {top}px, displacement {delta}px";
    }
}

// Which copy of the screen is the first to show the result. Pictures are shades of gray, row by row.
public sealed class BenchmarkSight
{
    public readonly record struct Found(int Visible, int Settled, int Ink, double Alike);

    // Search rows can change height. Count new text inside the measured
    // lines only, never the keyboard outline around a newly selected row.
    public readonly record struct Band(int Top, int Bottom);
    public int LastInk { get; private set; }
    public double LastAligned { get; private set; }
    public double LastAlike { get; private set; }
    public (int X, int Y) LastShift { get; private set; }

    private const int LeastInk = 64, Samples = 4000;
    private readonly (int X, int Y, int Shade)[] points = new (int, int, int)[Samples];

    // No pixel differs by more than the last bits of a fade.
    public static bool Still(byte[] a, byte[] b, int count)
    {
        for (int i = 0; i < count; i++) if (Math.Abs(a[i] - b[i]) > 2) return false;
        return true;
    }

    // The last copy is the final picture. Its ink is what stands out from the background and was not there before the input.
    // A copy shows the result once it is at least halfway from the old picture to the final one, and so are all later copies.
    // Lists move their rows into place, so ink also counts up to a short slide away. Null means that there is no such evidence.
    public Found? Find(byte[]? before, List<byte[]> copies, int width, int height, int slide, List<Band>? lines = null)
    {
        LastInk = 0;
        LastAligned = LastAlike = 0;
        LastShift = default;
        int count = width * height, used = 0;
        var final = copies[^1];
        var shades = new int[256];
        for (int i = 0; i < count; i++) shades[final[i]]++;
        int ground = Array.IndexOf(shades, shades.Max());

        var text = lines == null ? null : new bool[height];
        if (lines != null)
            foreach (var line in lines)
                for (int y = Math.Max(line.Top, 0); y < Math.Min(line.Bottom, height); y++) text![y] = true;

        bool Ink(int i)
        {
            if (text != null && !text[i / width]) return false;
            int contrast = Math.Abs(final[i] - ground);
            return contrast >= 40 && (before == null || Math.Abs(final[i] - before[i]) * 10 >= contrast * 6);
        }

        double At(byte[] copy, int dx, int dy)
        {
            double sum = 0;
            for (int i = 0; i < used; i++)
            {
                var (x, y, shade) = points[i];
                (x, y) = (x + dx, y + dy);
                if (x < 0 || y < 0 || x >= width || y >= height) continue;
                sum += Math.Max(0, 1 - Math.Abs(copy[y * width + x] - shade) / (double)Math.Abs(shade - ground));
            }
            return sum / used;
        }

        double Shown(byte[] copy)
        {
            double best = At(copy, 0, 0);
            if (ReferenceEquals(copy, before)) LastAligned = best;
            for (int by = 1; by <= slide; by++)
                foreach (var (dx, dy) in new[] { (by, 0), (-by, 0), (0, by), (0, -by) })
                {
                    double score = At(copy, dx, dy);
                    if (score <= best) continue;
                    best = score;
                    if (ReferenceEquals(copy, before)) LastShift = (dx, dy);
                }
            return best;
        }

        int ink = 0, seen = 0;
        for (int i = 0; i < count; i++) if (Ink(i)) ink++;
        LastInk = ink;
        if (ink < LeastInk) return null;
        int step = (ink + Samples - 1) / Samples;
        for (int i = 0; i < count; i++) if (Ink(i) && seen++ % step == 0) points[used++] = (i % width, i / width, final[i]);

        double alike = before == null ? 0 : Shown(before), least = (1 + alike) / 2;
        LastAlike = alike;
        if (alike > 0.5) return null;
        int visible = copies.Count - 1, settled = visible;
        while (visible > 0 && Shown(copies[visible - 1]) >= least) visible--;
        while (settled > 0 && Still(copies[settled - 1], final, count)) settled--;
        return new(visible, settled, ink, alike);
    }
}

// Runs before a mailbox is prepared, so a broken instrument stops there.
public static class BenchmarkChecks
{
    private const int Width = 240, Height = 44;

    // Two lines of strokes in place of text. Each seed draws other ones.
    private static byte[] Paint(uint seed, int dx = 0, double strength = 1)
    {
        var picture = new byte[Width * Height];
        Array.Fill(picture, (byte)249);
        for (int x = 0; x < Width; x++)
            for (int line = 0; line < 2; line++)
            {
                uint mix = unchecked(seed * 374761393u + (uint)(x / 2) * 668265263u + (uint)line * 2246822519u);
                mix = unchecked((mix ^ (mix >> 13)) * 1274126177u);
                if (((mix ^ (mix >> 16)) & 7) != 0) continue;
                for (int y = 4 + line * 20; y < 16 + line * 20; y++)
                    if (x + dx is >= 0 and < Width) picture[y * Width + x + dx] = (byte)(249 - 219 * strength);
            }
        return picture;
    }

    public static void Run()
    {
        static void Check(bool holds, string what) { if (!holds) throw new InvalidOperationException("Benchmark self-check: " + what); }
        var target = ("personal", "a");
        var next = ("work", "b");
        var after = ("personal", "c");
        var archive = new BenchmarkAnchor(next, after, 217);
        var undo = new BenchmarkAnchor(target, next, archive.Top);
        Check(archive.Problem(next, after, 217) == null && undo.Problem(target, next, 217) == null, "original top");
        Check(archive.Problem(next, after, 218) == null && undo.Problem(target, next, 216) == null, "one pixel of rounding");
        Check(archive.Problem(("personal", "b"), after, 217) != null && archive.Problem(("work", "c"), after, 217) != null &&
            archive.Problem(next, target, 217) != null, "wrong account, thread or following row");
        Check(undo.Problem(next, after, 217) != null, "successor still in place after undo");
        Check(archive.Problem(next, after, 215) != null && undo.Problem(target, next, 219) != null, "displaced rows");
        byte[] old = Paint(1), result = Paint(2), blank = Paint(2, strength: 0);
        (int, int)? Find(byte[]? before, params byte[][] copies) =>
            new BenchmarkSight().Find(before, [.. copies], Width, Height, 12) is { } found ? (found.Visible, found.Settled) : null;
        Check(Find(old, old, blank, result, result) == (2, 2), "appears");
        Check(Find(old, old, Paint(2, dx: 8), Paint(2, dx: 1), result, result) == (1, 3), "slides into place");
        Check(Find(old, old, Paint(2, dx: 20), result) == (2, 2), "too far away");
        Check(Find(old, blank, Paint(2, strength: 0.3), Paint(2, strength: 0.9), result) == (2, 3), "fades in");
        Check(Find(old, result, old, result) == (2, 2), "shows and leaves again");
        Check(Find(null, blank, result) == (1, 1), "first picture");
        Check(Find(old, old, old) == null && Find(old, blank, blank) == null, "no evidence");
        var text = new BenchmarkSight();
        List<BenchmarkSight.Band> bands = [new(4, 16), new(24, 36)];
        var rim = (byte[])blank.Clone();
        Array.Fill(rim, (byte)31, 0, Width * 2);
        var outlined = (byte[])result.Clone();
        Array.Copy(rim, outlined, Width * 2);
        Check(text.Find(blank, [rim], Width, Height, 12, bands) == null && text.LastInk == 0, "ignore a focus border");
        Check(text.Find(old, [old, rim, outlined, outlined], Width, Height, 12, bands) is { Visible: 2, Settled: 2 },
            "wait for the new text after the focus border");
        Check(text.Find(old, [Paint(1, dx: 8)], Width, Height, 12, bands) == null && text.LastAlike > 0.5,
            "reject displaced previous text");
        Check(text.Find(old, [old, old], Width, Height, 12, bands) == null &&
            text.Find(old, [blank], Width, Height, 12, bands) == null, "no text evidence");
        Check(BenchmarkPage.Hash(["work-t000000", "personal-t000001"]) == 0x32a147ebae0ca333UL, "digest");
        Check(BenchmarkClock.At(Stopwatch.Frequency) == 1_000_000_000, "clock");
        var call = new BenchmarkCall();
        call.Encode("""{"op":"list","limit":50}""");
        call.Finish(1, """{"commandWaitNs":11,"data":{"text":"\"engineNs\":7, \"commandWaitNs\":99"},"engineNs":42,"ok":true}""");
        Check(call is { Data: 1, Engine: 42, CommandWait: 11, Op: "list", Limit: 50 }, "engine time");
        var displayed = new Message("work", "msg", "quote", "", "", [], "ava@example.test", "Ava", [], [], "",
            "Estimate", "650", 1, false, false, "inbox", [], [], "r");
        var opened = new BenchmarkCall();
        var refreshed = new BenchmarkCall();
        foreach (var read in new[] { opened, refreshed })
        {
            read.Encode("""{"op":"thread"}""");
            read.Finish(new[] { read == opened ? displayed : displayed with { } }, """{"engineNs":12}""");
        }
        opened.PreparedReader(BenchmarkClock.Now);
        refreshed.PreparedReader(BenchmarkClock.Now);
        BenchmarkCall.ApplyingReader((Message[])opened.Data!);
        Check(opened.Reader is { ApplyingNs: > 0 } && refreshed.Reader is { ApplyingNs: 0 }, "time the displayed reply only");
        var calls = BenchmarkCall.All();
        Check(BenchmarkCall.ForReader(calls, displayed) == opened, "keep the rendered read after a refresh");
        Check(BenchmarkCall.ForReader(calls, displayed with { }) == null, "require the displayed message");
        Check(BenchmarkCall.ForReader(calls, null) == null, "missing rendered message");
        BenchmarkCall.Clear();
    }
}
#endif
