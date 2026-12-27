using System.Runtime.InteropServices;
using System.Runtime.InteropServices.WindowsRuntime;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media.Imaging;

namespace Spoke.Desktop;

// A pairing code as one bitmap, black on white in every theme, with the margin that cameras need. It exists only in memory.
internal static class PairingCode
{
    private const int Margin = 4;

    // From the smallest QR code to the largest.
    internal static bool Valid(string[] rows) => rows.Length is >= 21 and <= 177 && rows.Length % 4 == 1 &&
        rows.All(row => row.Length == rows.Length && row.All(c => c is '0' or '1'));

    // Every module gets the same whole number of screen pixels. Otherwise Windows would scale the picture and blur it.
    internal static bool TryDraw(Image image, string[] rows, double room, double scale)
    {
        int modules = rows.Length + 2 * Margin;
        int side = (int)(room * scale / modules);
        if (side < 1)
        {
            image.Source = null;
            return false;
        }
        int width = modules * side;
        var pixels = new uint[width * width];
        Array.Fill(pixels, 0xFFFFFFFF);
        for (int y = 0; y < rows.Length; y++)
            for (int x = 0; x < rows.Length; x++)
            {
                if (rows[y][x] != '1') continue;
                for (int line = 0; line < side; line++)
                    pixels.AsSpan(((y + Margin) * side + line) * width + (x + Margin) * side, side).Fill(0xFF000000);
            }
        var bitmap = new WriteableBitmap(width, width);
        MemoryMarshal.AsBytes(pixels.AsSpan()).ToArray().CopyTo(bitmap.PixelBuffer);
        bitmap.Invalidate();
        image.Width = image.Height = width / scale;
        image.Source = bitmap;
        return true;
    }
}
