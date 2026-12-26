#if SPOKE_BENCHMARK
using System.Runtime.InteropServices;
using Windows.Graphics;
using Windows.System;

namespace Spoke.Desktop;

// Why a launch cannot count, in words for the person at the computer.
internal sealed class BenchmarkStop(string reason) : Exception(reason);

// One input and what must appear. The window records receipt, frame and observer handoff.
internal sealed class BenchmarkTrial(string name, Func<bool> goal)
{
    public string Name => name;
    public Func<bool> Goal => goal;
    // UI-thread progress for diagnosing a timed list failure.
    public BenchmarkPage? Expected { get; init; }
    public int Fills, Frames, FramesSinceFill;
    public string LastFrame = "none";
    // Where on the screen to look. Unknown before the first list has a place.
    public RectInt32? Place;
    public List<BenchmarkSight.Band>? Lines;
    public VirtualKey Key;
    public long Start, Received, Drawn, ReadyNs;
    public MailPage? Page;
    public Message? Newest;
    public readonly ManualResetEventSlim Ready = new();
}

// The last copy without the result ran from Hidden to HiddenEnd, the first one with it from VisibleStart to Visible.
// If the very first copy shows the result, no copy missed it: HiddenEnd is 0 and Hidden only repeats the time of the frame.
internal sealed record BenchmarkView(long Hidden, long HiddenEnd, long VisibleStart, long Visible, long Settled,
    long FirstCopyStart, long FirstCopyEnd, int FirstMatchIndex, long DwmFlushNs, long FinalCopyStart, long FinalCopyEnd,
    int Copies, int Ink, double Alike, byte[]? Picture);

// Sends input as a keyboard does and looks at the screen, on a thread of its own. A busy window delays neither.
internal sealed class BenchmarkScreen(nint window)
{
    private const long Millisecond = 1_000_000, Rest = 150 * Millisecond, Patience = 20_000 * Millisecond, Restless = 5_000 * Millisecond;
    private readonly BenchmarkSight sight = new();
    // Kept from trial to trial, so the copies cause no garbage collection. The first one is the picture before the input.
    private readonly List<byte[]> pictures = [];
    private int[] pixels = [];

    public long Bytes => pictures.Sum(p => (long)p.Length) + pixels.Length * 4L;
    public double Scale => GetDpiForWindow(window) / 96.0;

    public Task<BenchmarkView> Observe(BenchmarkTrial trial, long pause, Action<BenchmarkTrial>? input, int slide, bool keep)
    {
        var done = new TaskCompletionSource<BenchmarkView>(TaskCreationOptions.RunContinuationsAsynchronously);
        new Thread(() =>
        {
            try { done.SetResult(Look(trial, pause, input, slide, keep)); }
            catch (Exception e) { done.SetException(e); }
        }) { IsBackground = true, Name = "Benchmark" }.Start();
        return done.Task;
    }

    private BenchmarkView Look(BenchmarkTrial trial, long pause, Action<BenchmarkTrial>? input, int slide, bool keep)
    {
        nint screen = GetDC(0);
        if (screen == 0) throw new BenchmarkStop("Windows gave no access to the screen.");
        Frame? frame = null;
        try
        {
            if (trial.Place is RectInt32 known)
            {
                Clear(known);
                frame = new(screen, known);
                frame.Copy(Picture(0, known), pixels);
            }
            bool old = frame != null;
            if (input != null)
            {
                Wait(BenchmarkClock.Now + pause);
                input(trial);
            }
            // The first list also waits for the program to start.
            if (!trial.Ready.Wait(TimeSpan.FromMilliseconds((input == null ? 3 : 1) * Patience / Millisecond)))
                throw new BenchmarkStop($"{trial.Name}: the window did not draw the expected result." + (input == null ? ""
                    : trial.Received == 0 ? " It did not get the input."
                    : trial.Name == "typed.update" ? " Use an English keyboard layout without an input method." : ""));
            var place = trial.Place!.Value;
            frame ??= new(screen, place);
            int count = place.Width * place.Height;
            var times = new List<(long Start, long End, long FlushNs)>(32);
            long stillEnd = 0, flushNs = 0;
            while (true)
            {
                if (times.Count > 0)
                {
                    // Read the desktop again without waiting for a compositor fence on early retries.
                    // Sleep and capture costs stay in elapsed time. Only actual DwmFlush calls count as flushes.
                    if (BenchmarkCadence.PassiveDelayMs(times.Count, times[0].Start, times[^1].Start, BenchmarkClock.Now) is int delay)
                    {
                        if (delay > 0) Thread.Sleep(delay);
                    }
                    else
                    {
                        long before = BenchmarkClock.Now;
                        int result = DwmFlush();
                        flushNs += BenchmarkClock.Now - before;
                        Marshal.ThrowExceptionForHR(result);
                    }
                }
                var picture = Picture(times.Count + 1, place);
                var (start, end) = frame.Copy(picture, pixels);
                // The match is known only after settling. Keep the cumulative wait at each copy.
                times.Add((start, end, flushNs));
                if (times.Count == 1 || !BenchmarkSight.Still(picture, pictures[times.Count - 1], count)) stillEnd = end;
                // Neither bounding capture contributes to the quiet interval.
                long quiet = Math.Max(0, start - stillEnd);
                if (quiet >= Rest && sight.Find(old ? pictures[0] : null, pictures.GetRange(1, times.Count), place.Width, place.Height, slide, trial.Lines)
                    is BenchmarkSight.Found found && start - times[found.Settled].End >= Rest)
                {
                    Clear(place);
                    var (hidden, hiddenEnd, _) = found.Visible == 0 ? (trial.Drawn, 0L, 0L) : times[found.Visible - 1];
                    var (visibleStart, visible, wait) = times[found.Visible];
                    return new(hidden, hiddenEnd, visibleStart, visible, times[found.Settled].End,
                        times[0].Start, times[0].End, found.Visible + 1, wait, start, end,
                        times.Count, found.Ink, found.Alike, keep ? Bitmap(place, old, found.Visible + 1, times.Count) : null);
                }
                if (end - trial.Drawn > Restless)
                {
                    // Measure the last picture even if the strip was never still.
                    var last = sight.Find(old ? pictures[0] : null, pictures.GetRange(1, times.Count), place.Width, place.Height, slide, trial.Lines);
                    long final = last == null ? 0 : Math.Max(0, start - times[last.Value.Settled].End) / Millisecond;
                    throw new BenchmarkStop($"{trial.Name}: its place on the screen stayed blank, unchanged or in motion. " +
                        $"Copies={times.Count}, quiet={quiet / Millisecond} ms, final={final} ms, ink={sight.LastInk}, " +
                        $"aligned={sight.LastAligned:F3}, alike={sight.LastAlike:F3}, shift={sight.LastShift}, bands={trial.Lines?.Count}.");
                }
            }
        }
        finally
        {
            frame?.Dispose();
            ReleaseDC(0, screen);
        }
    }

    private byte[] Picture(int index, RectInt32 place)
    {
        int count = place.Width * place.Height;
        while (pictures.Count <= index) pictures.Add([]);
        if (pictures[index].Length < count) pictures[index] = GC.AllocateUninitializedArray<byte>(count);
        if (pixels.Length < count) pixels = GC.AllocateUninitializedArray<int>(count);
        return pictures[index];
    }

    // Before, first visible and final, one above the other. An uncompressed 8-bit bitmap in shades of gray.
    private byte[] Bitmap(RectInt32 place, bool old, int visible, int final)
    {
        int[] parts = old ? [0, visible, final] : [visible, final];
        int row = (place.Width + 3) / 4 * 4, height = place.Height * parts.Length;
        using var bytes = new MemoryStream();
        using var file = new BinaryWriter(bytes);
        file.Write((ushort)0x4D42); file.Write(1078 + row * height); file.Write(0); file.Write(1078);
        // A negative height starts with the top row.
        file.Write(40); file.Write(place.Width); file.Write(-height); file.Write((ushort)1); file.Write((ushort)8);
        file.Write(0); file.Write(row * height); file.Write(0); file.Write(0); file.Write(256); file.Write(0);
        for (int shade = 0; shade < 256; shade++) file.Write(shade * 0x010101);
        foreach (int part in parts)
            for (int y = 0; y < place.Height; y++)
            {
                file.Write(pictures[part], y * place.Width, place.Width);
                for (int x = place.Width; x < row; x++) file.Write((byte)0);
            }
        file.Flush();
        return bytes.ToArray();
    }

    // Windows wakes a sleeping thread only every 15.6 ms. The rest of the wait spins, so that inputs do not fall into step with its clock.
    private static void Wait(long due)
    {
        while (due - BenchmarkClock.Now > 17 * Millisecond) Thread.Sleep(1);
        while (BenchmarkClock.Now < due) Thread.SpinWait(50);
    }

    // Time starts right before Windows gets the key. A window that is still busy finds it waiting, as with a real keyboard.
    public void Press(BenchmarkTrial trial, VirtualKey key)
    {
        if (GetForegroundWindow() != window) throw new BenchmarkStop("Another window came to the front. Leave the computer alone during a run.");
        var down = new Input { Type = 1, Key = (ushort)key, Scan = (ushort)MapVirtualKeyW((uint)key, 0) };
        Input[] both = [down, down with { Flags = 2 }];
        (trial.Key, trial.Start) = (key, BenchmarkClock.Now);
        if (SendInput(2, both, Marshal.SizeOf<Input>()) != 2) throw new BenchmarkStop("Windows did not accept a key.");
    }

    // Time starts with the last letter.
    public void Type(BenchmarkTrial trial, string word)
    {
        long due = BenchmarkClock.Now;
        // Received belongs to the last letter, so the others must not look like it.
        var letters = new BenchmarkTrial(trial.Name, trial.Goal);
        foreach (char letter in word.ToUpperInvariant()[..^1])
        {
            Press(letters, (VirtualKey)letter);
            Wait(due += 35 * Millisecond);
        }
        Press(trial, (VirtualKey)char.ToUpperInvariant(word[^1]));
    }

    public RectInt32 OnScreen(double x, double y, double width, double height)
    {
        var origin = new Spot();
        ClientToScreen(window, ref origin);
        double scale = Scale;
        return new(origin.X + (int)Math.Round(x * scale), origin.Y + (int)Math.Round(y * scale), (int)(width * scale), (int)(height * scale));
    }

    // Everything else on the screen has to stay out of the picture.
    private void Clear(RectInt32 place)
    {
        if (GetForegroundWindow() != window) throw new BenchmarkStop("Spoke is not the front window. Leave the computer alone during a run.");
        var (right, bottom) = (place.Width - 1, place.Height - 1);
        foreach (var (x, y) in new[] { (0, 0), (right, 0), (0, bottom), (right, bottom), (right / 2, bottom / 2) })
            if (GetAncestor(WindowFromPoint(new Spot { X = place.X + x, Y = place.Y + y }), 2) != window)
                throw new BenchmarkStop("Something covers the window. Turn on Do not disturb and close windows that stay on top.");
        if (GetCursorPos(out var pointer) && GetAncestor(WindowFromPoint(pointer), 2) == window)
            throw new BenchmarkStop("Keep the pointer out of the window.");
    }

    public static void MovePointer(int x, int y) => SetCursorPos(x, y);

    // Whether the PC runs on a battery or saves power, and whether it is used from another one.
    public static (bool Battery, bool Saver, bool Remote, int Refresh) Conditions()
    {
        nint screen = GetDC(0);
        int refresh = GetDeviceCaps(screen, 116);
        ReleaseDC(0, screen);
        bool known = GetSystemPowerStatus(out var power);
        return (!known || power.Line == 0, known && power.Saver == 1, GetSystemMetrics(0x1000) != 0, refresh);
    }

    // Processor time of the whole computer since it started: all of it, and the part in use.
    public static (long All, long Used) Processors() =>
        GetSystemTimes(out long idle, out long kernel, out long user) ? (kernel + user, kernel + user - idle) : (0, 0);

    // The part of the screen under observation, copied by Windows into memory of this process.
    private sealed class Frame : IDisposable
    {
        private readonly nint screen, memory, bitmap, before, bits;
        private readonly RectInt32 place;

        public Frame(nint screen, RectInt32 place)
        {
            (this.screen, this.place) = (screen, place);
            var format = new BitmapInfo { Size = 40, Width = place.Width, Height = -place.Height, Planes = 1, Depth = 32 };
            memory = CreateCompatibleDC(screen);
            bitmap = CreateDIBSection(screen, ref format, 0, out bits, 0, 0);
            if (memory == 0 || bitmap == 0) throw new BenchmarkStop("Windows gave no memory for a copy of the screen.");
            before = SelectObject(memory, bitmap);
        }

        public (long Start, long End) Copy(byte[] picture, int[] pixels)
        {
            long start = BenchmarkClock.Now;
            bool copied = BitBlt(memory, 0, 0, place.Width, place.Height, screen, place.X, place.Y, 0x00CC0020) && GdiFlush();
            long end = BenchmarkClock.Now;
            if (!copied) throw new BenchmarkStop("Windows did not allow a copy of the screen.");
            int count = place.Width * place.Height;
            Marshal.Copy(bits, pixels, 0, count);
            for (int i = 0; i < count; i++)
            {
                int color = pixels[i];
                picture[i] = (byte)(((color & 255) + ((color >> 7) & 510) + ((color >> 16) & 255)) >> 2);
            }
            return (start, end);
        }

        public void Dispose()
        {
            SelectObject(memory, before);
            DeleteObject(bitmap);
            DeleteDC(memory);
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct Spot { public int X, Y; }

    // The 40 bytes of INPUT on x64, with only the fields of a key.
    [StructLayout(LayoutKind.Explicit, Size = 40)]
    private struct Input
    {
        [FieldOffset(0)] public uint Type;
        [FieldOffset(8)] public ushort Key;
        [FieldOffset(10)] public ushort Scan;
        [FieldOffset(12)] public uint Flags;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct BitmapInfo
    {
        public uint Size;
        public int Width, Height;
        public ushort Planes, Depth;
        public uint Compression, Bytes;
        public int Across, Down;
        public uint Colors, Important;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct PowerStatus { public byte Line, Charge, Percent, Saver; public int Left, Full; }

    [DllImport("user32")] private static extern nint GetDC(nint window);
    [DllImport("user32")] private static extern int ReleaseDC(nint window, nint context);
    [DllImport("user32")] private static extern nint GetForegroundWindow();
    [DllImport("user32")] private static extern uint GetDpiForWindow(nint window);
    [DllImport("user32")] private static extern bool ClientToScreen(nint window, ref Spot point);
    [DllImport("user32")] private static extern nint WindowFromPoint(Spot point);
    [DllImport("user32")] private static extern nint GetAncestor(nint window, uint kind);
    [DllImport("user32")] private static extern bool GetCursorPos(out Spot point);
    [DllImport("user32")] private static extern bool SetCursorPos(int x, int y);
    [DllImport("user32")] private static extern uint MapVirtualKeyW(uint code, uint kind);
    [DllImport("user32", SetLastError = true)] private static extern uint SendInput(uint count, [In] Input[] inputs, int size);
    [DllImport("user32")] private static extern int GetSystemMetrics(int index);
    [DllImport("gdi32")] private static extern nint CreateCompatibleDC(nint context);
    [DllImport("gdi32")] private static extern nint CreateDIBSection(nint context, ref BitmapInfo format, uint usage, out nint bits, nint section, uint offset);
    [DllImport("gdi32")] private static extern nint SelectObject(nint context, nint item);
    [DllImport("gdi32")] private static extern bool BitBlt(nint target, int x, int y, int width, int height, nint source, int left, int top, uint mode);
    [DllImport("gdi32")] private static extern bool GdiFlush();
    [DllImport("gdi32")] private static extern bool DeleteObject(nint item);
    [DllImport("gdi32")] private static extern bool DeleteDC(nint context);
    [DllImport("gdi32")] private static extern int GetDeviceCaps(nint context, int index);
    [DllImport("dwmapi")] private static extern int DwmFlush();
    [DllImport("kernel32")] private static extern bool GetSystemPowerStatus(out PowerStatus status);
    [DllImport("kernel32")] private static extern bool GetSystemTimes(out long idle, out long kernel, out long user);
}
#endif
