using System.Text.Json;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class PictureTests
{
    public static readonly (string Name, Func<Task> Run)[] All =
    [
        ("picture layout decoding and equality", Decoding),
        ("invalid picture layouts keep the text", Invalid),
        ("repeated remote picture references and fallback", References),
        ("repeated picture reads stay within one load pass", RepeatedLoads),
        ("pictures between text, styles and links", Placement),
        ("search highlight around pictures", Highlight),
        ("picture descriptions already in the text", Descriptions),
        ("image notices after loading", Notices),
        ("picture sizes and shared memory", Sizes),
        ("transparent picture contrast in both reader themes", Contrast),
        ("reader image requests", Requests),
        ("reader image policy for one message", Policy),
        ("unusable reader image policies", PolicyRefused),
        ("asking for images ends with the visit", Visit),
        ("a revoked permission after coming back", Revoked),
        ("refused reader images", Refused),
        ("canceled reader image", Canceled),
        ("finding images in older mail", Older),
        ("remote images wait for an opened message", Opened),
        ("remote images of mail that arrives later", Late),
        ("remote images wait for the window", Inactive)
    ];


    private const string Body = "Hi 📬 there";

    private static Message Read(object? pictures, string body = Body, string folder = "inbox", string[]? labels = null, object? links = null) =>
        Wire.Decode<Message>(Wire.Encode(new { ok = true, data = new
        {
            accountId = "a", threadId = "t", id = "m", revision = "r", folder, labels = labels ?? [], attachments = Array.Empty<object>(),
            body, pictures, webLinks = links
        } }));

    private static object Layout(params (int Offset, string Alt, bool Remote)[] items) => new
    {
        version = "v1", sender = "sam@example.org", items = items.Select(i => new { offset = i.Offset, alt = i.Alt, remote = i.Remote })
    };

    private static Task Decoding()
    {
        var older = Read(null);
        That(older is { Pictures: null, ImagesScanned: false } && older.ReaderPictures() == null, "Mail from an earlier engine has no pictures");
        var message = Read(Layout((0, "Logo", false), (Body.Length, "", true)));
        That(message.ReaderPictures() is { Version: "v1", Sender: "sam@example.org", Items: [{ Remote: false, Alt: "Logo" }, { Remote: true }] },
            "Keep the version, the sender and every item in the engine's order");
        That(message.Pictures == Read(Layout((0, "Logo", false), (Body.Length, "", true))).Pictures, "An unchanged layout is equal after another read");
        That(message.Pictures != Read(Layout((0, "Logo", true), (Body.Length, "", true))).Pictures, "A changed item is not");
        That(!message.Pictures!.ToString().Contains("sam") && !message.Pictures.Items[0].ToString().Contains("Logo"), "Nothing readable reaches a log");
        That(Read(new { version = "v1", items = new[] { new { offset = 0, alt = "", remote = true } } }).ReaderPictures() is { Sender: null },
            "The sender is optional");
        return Task.CompletedTask;
    }

    private static Task Invalid()
    {
        void None(object? pictures, string why)
        {
            var message = Read(pictures);
            That(message.ReaderPictures() == null && message.Body == Body, why);
        }
        None("pictures", "A wrong type");
        None(new { version = "v1", items = Array.Empty<object>() }, "No items");
        None(new { version = " ", items = new[] { new { offset = 0, alt = "", remote = true } } }, "No version");
        None(new { version = "v1", items = new object?[] { null } }, "An empty item");
        None(new { version = "v1", items = new[] { new { offset = 0, alt = "" } } }, "An item that does not say whether it is remote");
        None(Layout((-1, "", true)), "A negative position");
        None(Layout((0, "", true), (Body.Length + 1, "", true)), "A position after the end");
        None(Layout((4, "", true)), "A position inside a surrogate pair");
        None(Layout([.. Enumerable.Repeat((0, "", true), 65)]), "Too many items");
        That(Read(Layout([.. Enumerable.Repeat((0, "", true), 64)])).ReaderPictures()?.Items.Length == 64, "The full count is valid");
        That(Read(Layout((0, "", true)), folder: "drafts").ReaderPictures() == null &&
            Read(Layout((0, "", true)), labels: ["spoke:body-unavailable"]).ReaderPictures() == null, "Drafts and incomplete mail show none");
        return Task.CompletedTask;
    }

    private static Message Repeated() => Read(new
    {
        version = "v1",
        items = new object[]
        {
            new { offset = 5, alt = "Header", remote = true },
            new { offset = 1, alt = "Local", remote = false },
            new { offset = 0, alt = "Small", remote = true, sameAs = 0 },
            new { offset = 5, alt = "Header", remote = true },
            new { offset = Body.Length, alt = "Footer", remote = true, sameAs = 0 }
        }
    });

    private static Task References()
    {
        var pictures = Repeated().ReaderPictures()!;
        That(pictures == Repeated().Pictures && pictures == Read(pictures).Pictures, "References survive a fresh read and round trip");
        var groups = pictures.LoadGroups([0, 1, 2, 3, 4]).ToArray();
        That(groups.Length == 3 && groups[0].SequenceEqual([0, 2, 4]) && groups[1].SequenceEqual([1]) && groups[2].SequenceEqual([3]),
            "Only explicitly repeated remote images share a read, even with identical captions and offsets");
        var placed = PictureLayout.Place(pictures, [(Body, 0, 7)]).ToArray();
        That(placed.Where(p => p.Picture != null).Select(p => p.Picture).SequenceEqual([2, 1, 0, 3, 4]) &&
            placed.Single(p => p.LinkIndex == 7).Text == Body && pictures.Items[2].Alt == "Small" && pictures.Items[4].Alt == "Footer",
            "Placement order, link text and individual descriptions are independent of the read order");

        static object Hint(object value, bool remote = true) => new { offset = 0, remote, sameAs = value };
        var plain = new { offset = 0, remote = true };
        var mixed = Read(new
        {
            version = "v1",
            items = new object[]
            {
                plain, Hint(0), Hint(1), Hint(0, false), Hint(3), Hint(-1), Hint(6), Hint(8), plain,
                Hint("0"), Hint(9), Hint(0.5), Hint(long.MaxValue), Hint(false), Hint(new { index = 0 }), Hint(new[] { 0 }),
                new { offset = 0, remote = false }, Hint(16), Hint(0)
            }
        }).ReaderPictures()!;
        That(mixed.Items.Length == 19 && mixed.Items[1].SameAs == 0 && mixed.Items[^1].SameAs == 0 &&
            mixed.Items[2..^1].All(item => item.SameAs == null), "Ignore chains, local, negative, self, forward and malformed hints independently");
        That(Read(Layout((0, "", true), (0, "", true))).ReaderPictures()!.LoadGroups([0, 1]).Count() == 2,
            "Older manifests load every ordinal separately");
        return Task.CompletedTask;
    }

    private static async Task RepeatedLoads()
    {
        List<(string Account, string Version, int Index, bool Once)> calls = [];
        string? failure = null;
        await using var mail = new Mail(new Script().On("readerImages", request =>
        {
            calls.Add((request.GetProperty("accountId").GetString()!, request.GetProperty("version").GetString()!,
                request.GetProperty("index").GetInt32(), request.GetProperty("once").GetBoolean()));
            if (failure != null) throw new MailException(failure);
            return new { data = Convert.ToBase64String([(byte)calls.Count]) };
        }));
        var message = Repeated();
        List<(int Index, byte File)> shown = [];
        Task Place(int index, byte[] data)
        {
            shown.Add((index, data.Single()));
            return Task.CompletedTask;
        }
        async Task Load(Message current, bool once, params int[] waiting)
        {
            foreach (var group in current.ReaderPictures()!.LoadGroups(waiting))
                await mail.LoadReaderImageGroup(current, group, once, Place, CancellationToken.None);
        }

        await Load(message, true, 0, 1, 2, 3, 4);
        That(shown.SequenceEqual([(0, (byte)1), (2, (byte)1), (4, (byte)1), (1, (byte)2), (3, (byte)3)]),
            "Each waiting placement receives its own ordinal and the right file");
        await Load(message, true, 2, 4);
        await Load(message, false, 0, 2);
        await Load(message with { AccountId = "b" }, false, 0, 2);
        await Load(message with { Pictures = message.Pictures! with { Version = "v2" } }, false, 0, 2);
        That(calls.SequenceEqual([("a", "v1", 0, true), ("a", "v1", 1, false), ("a", "v1", 3, true), ("a", "v1", 2, true),
            ("a", "v1", 0, false), ("b", "v1", 0, false), ("a", "v2", 0, false)]),
            "Each pass requests a waiting ordinal with the current account, version and permission");

        shown.Clear();
        foreach (string code in new[] { "denied", "conflict", "unavailable" })
        {
            failure = code;
            int before = calls.Count;
            await Fails(code, () => Load(message, false, 0, 2, 4));
            That(calls.Count == before + 1 && shown.Count == 0, "A failed read neither places bytes nor retries a duplicate");
        }
        failure = null;
        using var visit = new CancellationTokenSource();
        var repeated = message.ReaderPictures()!.LoadGroups([0, 2, 4]).Single();
        var unrelated = Read(Layout((0, "", true), (0, "", false), (0, "", false), (0, "", true), (0, "", true)));
        int prior = calls.Count;
        await Fails("conflict", () => mail.LoadReaderImageGroup(unrelated, repeated, true, Place, visit.Token));
        That(calls.Count == prior && shown.Count == 0, "A group cannot override another manifest's placement rules");
        await Expect.Canceled(mail.LoadReaderImageGroup(message, repeated, true, (index, data) =>
        {
            visit.Cancel();
            return Place(index, data);
        }, visit.Token));
        That(shown.Count == 1 && shown[0].Index == 0, "Leaving between placements stops the remaining copies");
    }

    private static Task Placement()
    {
        static (string, int, int?, int?) Text(string text, int style = 0, int? link = null) => (text, style, link, null);
        static (string, int, int?, int?) Picture(int index) => ("", 0, null, index);
        static MessagePictures At(params int[] offsets) => new("v", null, [.. offsets.Select(o => new MessagePicture(o, "", true))]);

        That(PictureLayout.Place(At(0, 2, 2, 5), [("Hello", 0, null)]).SequenceEqual(
            [Picture(0), Text("He"), Picture(1), Picture(2), Text("llo"), Picture(3)]), "Pictures go at the start, inside and at the end");
        That(PictureLayout.Place(At(4, 1), [("ab", 1, null), ("cde", 2, null)]).SequenceEqual(
            [Text("a", 1), Picture(1), Text("b", 1), Text("cd", 2), Picture(0), Text("e", 2)]), "Items out of order keep their original index");
        That(PictureLayout.Place(At(2, 3, 5), [("ab", 0, null), ("cd", 0, 7), ("e", 1, 7), ("f", 0, null)]).SequenceEqual(
            [Text("ab"), Picture(0), Text("cd", 0, 7), Text("e", 1, 7), Picture(1), Picture(2), Text("f")]), "A link stays in one piece");
        That(PictureLayout.Place(At(1), [("ab", 0, 0), ("cd", 0, 1)]).SequenceEqual([Text("ab", 0, 0), Picture(0), Text("cd", 0, 1)]),
            "Two adjacent links can be parted");
        That(PictureLayout.Place(At(0, 0), [("", 0, null)]).SequenceEqual([Picture(0), Picture(1)]) &&
            PictureLayout.Place(At(0, 0), []).SequenceEqual([Picture(0), Picture(1)]), "A message can be pictures only");

        const string url = "https://example.org/a", text = "See " + url + " now";
        var message = Read(Layout((0, "", true), (10, "", true), (text.Length, "", false)), text,
            links: new[] { new WebLink(4, url.Length, "example.org", url) });
        var placed = PictureLayout.Place(message.ReaderPictures()!, MessageLinks.ReaderParts(message, true)).ToArray();
        That(string.Concat(placed.Select(p => p.Text)) == text && placed.Count(p => p.LinkIndex == 0) == 1 &&
            placed.Where(p => p.Picture != null).Select(p => p.Picture).SequenceEqual([0, 1, 2]), "The text and its links stay complete");
        return Task.CompletedTask;
    }

    private static Task Highlight()
    {
        That(PictureLayout.Highlight([], 4, 3) == (4, 3), "Without pictures nothing moves");
        That(PictureLayout.Highlight([0, 4, 20], 4, 3) == (6, 3), "Pictures before the match move it");
        That(PictureLayout.Highlight([5, 7], 4, 3) == (4, 4), "One inside the match makes it longer, and one after it does nothing");
        return Task.CompletedTask;
    }

    private static Task Descriptions()
    {
        That(new MessagePicture(2, " Hat ", true).Description("A Hat for you") == "", "A description at this place is not repeated");
        That(new MessagePicture(0, "Hat", true).Description("A Hat for you") == "Hat" && new MessagePicture(1, null, true).Description("A") == "",
            "Otherwise it stands in for the picture");
        return Task.CompletedTask;
    }

    private static Task Notices()
    {
        var message = Read(null) with { RemoteImages = 3, SuspectedTrackers = 1 };
        That(message.PrivacyNotice() == "2 remote images blocked.", "Only ordinary remote images count toward the inline notice");
        That(message.PrivacyNotice(2) == "" && message.TrackingDetails() == "1 possible tracking image blocked.",
            "The tracker stays in details after the other images load");
        That(message.PrivacyNotice(1, pending: 1) == "",
            "Do not warn about images still awaiting permission or automatic loading");
        That((message with { ReceiptRequested = true }).PrivacyNotice(2) == "Read receipt requested. Spoke won’t send one automatically.",
            "Loading images keeps the read receipt request visible");
        That((message with { SuspectedTrackers = 0 }).PrivacyNotice(3) == "", "Nothing is left to say");
        return Task.CompletedTask;
    }

    private static Task Sizes()
    {
        That(PictureFit.For(100, 50, 2) == new PictureFit(100, 50, 100, 50), "A small picture is not enlarged");
        That(PictureFit.For(3040, 1000, 1) == new PictureFit(760, 250, 760, 250), "A wide one fits the page");
        That(PictureFit.For(3040, 1000, 2) == new PictureFit(760, 250, 1520, 500), "A dense screen gets more detail");
        That(PictureFit.For(1000, 8000, 5) == new PictureFit(500, 4000, 250, 2000), "Scrolling height and bitmap detail have separate limits");
        var receipt = Read(Layout((0, "Receipt", false), (1, "Ticket", false))) with
        {
            ReaderHtml = """<img src="spoke-image://local/0"><img src="spoke-image://local/1" width="80">"""
        };
        That(Desktop.FormattedBody.Read(receipt)?.Blocks is [Desktop.FormattedBody.Picture full, Desktop.FormattedBody.Picture narrow] &&
            PictureFit.For(600, 3000, 1, full.Width, full.Height) == new PictureFit(600, 3000, 400, 2000) &&
            PictureFit.For(600, 3000, 2, narrow.Width, narrow.Height) == new PictureFit(80, 400, 160, 800),
            "Without a declared height a receipt keeps its width and a narrow ticket stays narrow");
        That(PictureFit.For(600, 3000, 2, maxHeight: 1024) == new PictureFit(200, 1000, 400, 2000),
            "An explicit height still limits the image");
        That(PictureFit.For(16384, 1, 1) is { Height: 1, PixelHeight: 1 }, "A thin line keeps one pixel");
        That(PictureFit.For(0, 5, 1) == null && PictureFit.For(16385, 1, 1) == null && PictureFit.For(uint.MaxValue, uint.MaxValue, 1) == null &&
            PictureFit.For(6000, 6000, 1) == null, "Refuse a picture that is too large to decode");
        That(PictureFit.For(760, 1000, 1)!.Value.Bytes == 760 * 1000 * 4, "Four bytes a pixel");
        var thumbnail = PictureFit.For(4000, 3000, 3, 80, 60);
        That(thumbnail is PictureFit fit && fit == new PictureFit(80, 60, 160, 120) && fit.Bytes * 20 < 2 * 1024 * 1024,
            "Twenty declared receipt thumbnails decode at display density within the shared budget");
        That(PictureFit.For(1000, 4000, 2, 80, 24) == new PictureFit(6, 24, 12, 48) &&
            PictureFit.For(6000, 6000, 1, 24, 24) == null && PictureFit.For(3040, 1000, 2, 9999, 9999) == PictureFit.For(3040, 1000, 2),
            "Declared bounds keep aspect ratio and cannot bypass source or display limits");

        var memory = new PictureBudget(100);
        That(memory.TryTake(60) && !memory.TryTake(41) && memory.TryTake(40) && !memory.TryTake(1), "Decoded pictures share one limit");
        memory.Return(60);
        That(memory.TryTake(60) && !memory.TryTake(long.MaxValue) && !memory.TryTake(-1), "What is freed can be used again");
        return Task.CompletedTask;
    }

    private static Task Contrast()
    {
        static PictureTone Ink(params ReadOnlySpan<uint> pixels)
        {
            var sample = new PictureSample();
            foreach (var pixel in pixels) sample.Add(pixel);
            return sample.Ink;
        }

        // Little-endian premultiplied BGRA, written as 0xAARRGGBB.
        const uint black = 0xff000000, white = 0xffffffff, gray = 0xff808080;
        That(Ink() == PictureTone.None && Ink(0, 0x0f000000) == PictureTone.None, "No visible ink");
        That(Ink(black, black) == PictureTone.None && Ink(white) == PictureTone.None, "Opaque graphics stay unchanged");
        That(Ink(0, black, black, black, black) == PictureTone.None, "Less than one quarter transparent");
        That(Ink(0x0f000000, white, white, white) == PictureTone.Light,
            "Alpha 15 counts as clear at the one quarter boundary");
        That(Ink(0, 0, 0, 0, 0, 0, 0, 0x10000000) == PictureTone.Dark, "Sparse dark text with alpha 16");
        That(Ink(0, 0x40404040) == PictureTone.Light, "Faint premultiplied white is light");
        That(Ink(0, black, white) == PictureTone.None && Ink(0, gray) == PictureTone.None,
            "Mixed and midtone designs need no backing");
        That(Ink(0, 0xff606060) == PictureTone.Dark && Ink(0, 0xffa0a0a0) == PictureTone.Light &&
            Ink(0, 0xff616161) == PictureTone.None && Ink(0, 0xff9f9f9f) == PictureTone.None, "Inclusive luma thresholds");
        That(Ink(0, 0xff00ff00) == PictureTone.Light && Ink(0, 0xffff5000) == PictureTone.None &&
            Ink(0, 0xff0050ff) == PictureTone.Dark, "Read the red, green and blue channels in BGRA order");
        That(Ink(0, black, 0x55555555) == PictureTone.Dark && Ink(0, black, 0x56565656) == PictureTone.None &&
            Ink(0, white, 0x55000000) == PictureTone.Light, "Three quarters of ink by alpha weight");
        const uint accent = 0xffe87722;
        That(Ink(0, white, white, accent) == PictureTone.Light && Ink(0, black, black, accent) == PictureTone.Dark &&
            Ink(0, black, accent, accent) == PictureTone.None, "Colored marks beside dark or light lettering");
        foreach (uint color in new[] { black, white })
        {
            var portrait = new PictureSample();
            for (int y = -63; y <= 63; y += 2)
                for (int x = -63; x <= 63; x += 2)
                    portrait.Add(x * x + y * y <= 64 * 64 ? color : 0);
            That(portrait.Ink == PictureTone.None, "Round photos retain transparent corners");
        }

        That(PictureSample.Backdrop(PictureTone.Dark, true) == PictureTone.Light &&
            PictureSample.Backdrop(PictureTone.Light, false) == PictureTone.Dark, "Back lettering that blends into the reader");
        That(PictureSample.Backdrop(PictureTone.Light, true) == PictureTone.None &&
            PictureSample.Backdrop(PictureTone.Dark, false) == PictureTone.None &&
            PictureSample.Backdrop(PictureTone.None, true) == PictureTone.None &&
            PictureSample.Backdrop(PictureTone.None, false) == PictureTone.None, "Keep readable graphics transparent");
        return Task.CompletedTask;
    }

    private static async Task Requests()
    {
        List<JsonElement> sent = [];
        await using var mail = new Mail(new Script().On("readerImages", request =>
        {
            lock (sent) sent.Add(request.Clone());
            return request.GetProperty("action").GetString() switch
            {
                "load" => new { data = Convert.ToBase64String([1, 2, 3]) },
                "policy" => new { allowed = true, onceOnly = false },
                "setFormatted" => new { always = false, formatted = false, senders = new[] { "sam@example.org" } },
                "setFormattedSender" => new
                {
                    always = false, formatted = false, senders = new[] { "sam@example.org" },
                    formattedSenders = request.GetProperty("allowed").GetBoolean() ? new[] { "Orders+Tea@example.org" } : Array.Empty<string>()
                },
                _ => new { always = false, senders = new[] { "sam@example.org" } }
            };
        }));
        var message = Read(Layout((0, "", false), (0, "", true)));
        That(await mail.ReaderImages("a") is { Always: false, Formatted: true, Senders: ["sam@example.org"], FormattedSenders: [] },
            "Older settings have no formatting exceptions");
        That(await mail.SetFormatted("a", false) is { Always: false, Formatted: false, Senders: ["sam@example.org"] },
            "Changing formatting preserves the image preference and sender list");
        That(await mail.SetFormattedSender("a", "Orders+Tea@example.org", true) is
            { Always: false, Formatted: false, Senders: ["sam@example.org"], FormattedSenders: ["Orders+Tea@example.org"] },
            "Formatting one sender grants no image permission");
        That(await mail.SetFormattedSender("a", "Orders+Tea@example.org", false) is
            { Always: false, Formatted: false, Senders: ["sam@example.org"], FormattedSenders: [] },
            "Removing a formatting rule leaves image permissions alone");
        That((await mail.ImagePolicy(message)).LoadsByItself, "The engine decides for the message");
        await mail.AlwaysLoadImages("a", true);
        await mail.AllowImageSender(message);
        await mail.RemoveImageSender("a", "sam@example.org");
        That((await mail.LoadReaderImage(message, 1, once: true)).SequenceEqual(new byte[] { 1, 2, 3 }), "Decode the file");
        await mail.LoadReaderImage(message, 1, once: false);
        await mail.LoadReaderImage(message, 0, once: true);

        string[] expected =
        [
            """{"op":"readerImages","accountId":"a","action":"status"}""",
            """{"op":"readerImages","accountId":"a","action":"setFormatted","formatted":false}""",
            """{"op":"readerImages","accountId":"a","action":"setFormattedSender","sender":"Orders+Tea@example.org","allowed":true}""",
            """{"op":"readerImages","accountId":"a","action":"setFormattedSender","sender":"Orders+Tea@example.org","allowed":false}""",
            """{"op":"readerImages","accountId":"a","action":"policy","messageId":"m","version":"v1"}""",
            """{"op":"readerImages","accountId":"a","action":"setMailbox","always":true}""",
            """{"op":"readerImages","accountId":"a","action":"allowSender","messageId":"m","version":"v1"}""",
            """{"op":"readerImages","accountId":"a","action":"removeSender","sender":"sam@example.org"}""",
            """{"op":"readerImages","accountId":"a","action":"load","messageId":"m","version":"v1","index":1,"once":true}""",
            """{"op":"readerImages","accountId":"a","action":"load","messageId":"m","version":"v1","index":1,"once":false}""",
            """{"op":"readerImages","accountId":"a","action":"load","messageId":"m","version":"v1","index":0,"once":false}"""
        ];
        That(sent.Count == expected.Length && sent.Zip(expected).All(pair =>
        {
            using var wanted = JsonDocument.Parse(pair.Second);
            return JsonElement.DeepEquals(pair.First, wanted.RootElement);
        }), "Send exactly the fields the engine accepts, and once only for a remote picture");
    }

    private static async Task Policy()
    {
        // The sender is allowed and so is the whole mailbox. Only the answer for this message counts.
        (bool Allowed, bool OnceOnly) answer = default;
        await using var mail = new Mail(new Script().On("readerImages", request => request.GetProperty("action").GetString() == "policy"
            ? new { allowed = answer.Allowed, onceOnly = answer.OnceOnly } : new { always = true, senders = new[] { "sam@example.org" } }));
        var message = Read(Layout((0, "", true)));
        async Task Expect(bool allowed, bool onceOnly, bool loads, bool lasting, string why)
        {
            answer = (allowed, onceOnly);
            var policy = await mail.ImagePolicy(message);
            That((policy.LoadsByItself, policy.OffersLasting) == (loads, lasting), why);
        }
        That((await mail.ReaderImages("a")).Always, "The mailbox setting stays readable");
        await Expect(false, false, false, true, "A new site from an allowed sender stays blocked, and can be allowed");
        await Expect(true, false, true, false, "An allowed message loads and has nothing more to offer");
        await Expect(false, true, false, false, "Spam and trash load only when asked, and offer nothing that lasts");
        await Expect(true, true, false, false, "Once only wins over allowed");
    }

    private static Task Visit()
    {
        ReaderImagePolicy blocked = new(false, false), allowed = new(true, false), junk = new(false, true);
        var request = new PictureRequest();
        That(!request.Loads(null, true) && !request.Loads(blocked, true) && !request.Loads(junk, true), "Opening a message is no permission");
        That(!request.Loads(allowed, false) && request.Loads(allowed, true), "An allowed message that is only selected waits until it is opened");
        That(!request.OffersLoad(null, true) && !request.OffersLoad(allowed, true) && request.OffersLoad(allowed, false) &&
            request.OffersLoad(blocked, true) && request.OffersLoad(junk, true), "Offer a choice only after policy and only when needed");

        request.AskOnce();
        That(new[] { null, blocked, allowed, junk }.All(policy => request.Loads(policy, false) && request.Keeps(policy)),
            "Once needs no policy, and lasts while the message is read");
        request.End();
        That(!request.Once && !request.Loads(blocked, true) && !request.Loads(junk, true) && !request.Loads(allowed, false),
            "Coming back does not load once again");

        request.AskAllowed();
        That(request.Loads(allowed, false) && !request.Loads(blocked, true) && !request.Loads(junk, true) && !request.Loads(null, true),
            "Allowing from now on still follows the engine");
        request.End();
        That(!request.Loads(allowed, false), "It opens nothing after the person left");
        return Task.CompletedTask;
    }

    private static async Task Revoked()
    {
        bool always = false;
        await using var mail = new Mail(new Script().On("readerImages", call =>
        {
            switch (call.GetProperty("action").GetString())
            {
                case "setMailbox":
                    always = call.GetProperty("always").GetBoolean();
                    return new { always, senders = Array.Empty<string>() };
                case "policy": return new { allowed = always, onceOnly = false };
                default: return always || call.GetProperty("once").GetBoolean() ? new { data = Convert.ToBase64String([1]) } : throw new MailException("denied");
            }
        }));
        var message = Read(Layout((0, "", true)));
        var request = new PictureRequest();
        await mail.AlwaysLoadImages("a", true);
        var policy = await mail.ImagePolicy(message);
        That(request.Loads(policy, true) && request.Keeps(policy), "Allowed and opened");
        That((await mail.LoadReaderImage(message, 0, request.Once)).Length == 1, "So it loads");

        request.AskOnce();
        request.End();
        await mail.AlwaysLoadImages("a", false);
        policy = await mail.ImagePolicy(message);
        That(!request.Loads(policy, true) && !request.Keeps(policy) && policy.OffersLasting, "Back from the settings it is blocked, and can be allowed again");
        await Fails("denied", () => mail.LoadReaderImage(message, 0, request.Once));
        That(request.Keeps(null), "Without an answer, what is shown stays");
        That(message.ReaderPictures() != null && message.Body == Body, "The text stays readable");
    }

    private static async Task PolicyRefused()
    {
        int calls = 0;
        Func<object?> reply = () => new { allowed = true, onceOnly = false };
        await using var mail = new Mail(new Script().On("readerImages", _ => { calls++; return reply(); }));
        var message = Read(Layout((0, "", true)));
        foreach (var other in new[] { message with { Pictures = null }, message with { Folder = "drafts" }, message with { Id = "" },
            message with { Labels = ["spoke:body-unavailable"] } })
            await Fails("conflict", () => mail.ImagePolicy(other));
        That(calls == 0, "Ask only about a message that shows pictures");
        foreach (string failure in new[] { "conflict", "invalid", "unavailable" })
        {
            reply = () => throw new MailException(failure);
            await Fails(failure, () => mail.ImagePolicy(message));
        }
        // An incomplete answer must not count as a permission, and neither may a missing onceOnly.
        foreach (object? incomplete in new object?[] { null, new { }, new { allowed = true }, new { onceOnly = false }, new { allowed = "true", onceOnly = false } })
        {
            reply = () => incomplete;
            ReaderImagePolicy? policy = null;
            try { policy = await mail.ImagePolicy(message); }
            catch (Exception e) when (e is JsonException or MailException) { }
            That(policy == null, "No permission without a complete answer");
        }
    }

    private static async Task Refused()
    {
        int calls = 0;
        object reply = new { data = "" };
        string? code = null;
        await using var mail = new Mail(new Script().On("readerImages", _ =>
        {
            calls++;
            return code == null ? reply : throw new MailException(code);
        }));
        var message = Read(Layout((0, "", true)));
        foreach (int index in new[] { -1, 1 }) await Fails("conflict", () => mail.LoadReaderImage(message, index, true));
        await Fails("conflict", () => mail.LoadReaderImage(message with { Pictures = null }, 0, true));
        await Fails("conflict", () => mail.LoadReaderImage(message with { Folder = "drafts" }, 0, true));
        await Fails("conflict", () => mail.AllowImageSender(message with { Pictures = message.Pictures! with { Sender = null } }));
        That(calls == 0, "Nothing invalid reaches the engine");
        await Fails("unavailable", () => mail.LoadReaderImage(message, 0, true));
        reply = new { data = Convert.ToBase64String(new byte[Mail.MostImageBytes + 1]) };
        await Fails("unavailable", () => mail.LoadReaderImage(message, 0, true));
        foreach (string failure in new[] { "denied", "conflict", "unavailable" })
        {
            code = failure;
            int before = calls;
            await Fails(failure, () => mail.LoadReaderImage(message, 0, false));
            That(calls == before + 1, "A failed image is not requested again");
        }
    }

    private static async Task Canceled()
    {
        var started = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        using var release = new ManualResetEventSlim();
        await using var mail = new Mail(new Script { Canceled = _ => release.Set() }.On("readerImages", _ =>
        {
            started.SetResult();
            That(release.Wait(TimeSpan.FromSeconds(10)), "Leaving the message cancels the request in the engine");
            return new { data = Convert.ToBase64String([1]) };
        }));
        using var visit = new CancellationTokenSource();
        var loading = mail.LoadReaderImage(Read(Layout((0, "", true))), 0, true, visit.Token);
        await started.Task;
        visit.Cancel();
        await Expect.Canceled(loading);
    }

    private static async Task Older()
    {
        var owner = new Account("a", "gmail", "kim@example.org", "Kim", [], "", false);
        var key = new ThreadKey("a", "t");
        var remote = Read(null) with { RemoteImages = 2, SuspectedTrackers = 1 };
        var file = Read(null) with { Attachments = [new("logo", "Image/PNG", "")] };
        That(Mail.CanFindImages(owner, key, remote) && Mail.CanFindImages(owner, key, file), "Offer it for a remote or an attached picture");
        foreach (var message in new[]
        {
            Read(null), remote with { SuspectedTrackers = 2 }, remote with { ImagesScanned = true }, remote with { Folder = "drafts" },
            remote with { Pictures = Read(Layout((0, "", true))).Pictures }, remote with { Labels = ["spoke:body-unavailable"] },
            remote with { ThreadId = "other" }, remote with { Revision = "" }, file with { Attachments = [new("a.svg", "image/svg+xml", "")] }
        }) That(!Mail.CanFindImages(owner, key, message), "Do not offer it without a reason");
        That(!Mail.CanFindImages(owner with { Sample = true }, key, remote) && !Mail.CanLoadMessage(owner, key, remote),
            "Sample mail stays offline, and the text is not missing");
        int calls = 0;
        await using var mail = new Mail(new Script().On("loadMessage", request =>
        {
            calls++;
            That(request.GetProperty("messageId").GetString() == "m" && request.GetProperty("messageRevision").GetString() == "r", "Name this version");
            return new { more = false, changed = 1 };
        }));
        await mail.LoadMessage(owner, key, remote, "synthetic");
        await Fails("conflict", () => mail.LoadMessage(owner, key, remote with { ImagesScanned = true }, "synthetic"));
        That(calls == 1, "Use the existing request for one message");
    }

    private static Task Opened()
    {
        ThreadKey one = new("a", "1"), two = new("a", "2");
        var visit = new ReaderVisit();
        visit.Start(one);
        That(!visit.Reads(one), "A message that is only selected was not opened");
        visit.Open(one);
        visit.Loaded(one, []);
        visit.Take(one);
        That(visit.Reads(one) && !visit.Reads(two), "It stays open after it was marked as read");
        visit.Start(two);
        That(!visit.Reads(one) && !visit.Reads(two), "Its neighbor takes its place without being opened");
        visit.Open(one);
        That(!visit.Reads(one), "Not before the reader shows it");
        visit.Start(one);
        That(visit.Reads(one), "Opened, then shown");
        visit.Cancel();
        That(!visit.Reads(one), "Leaving ends it");
        return Task.CompletedTask;
    }

    private static Task Late()
    {
        ThreadKey key = new("a", "t"), other = new("a", "2");
        Message first = Read(Layout((0, "", true))), late = first with { Id = "late" }, last = first with { Id = "last" };
        ReaderImagePolicy allowed = new(true, false);
        var request = new PictureRequest();
        var visit = new ReaderVisit();
        bool Loads(Message message) => request.Loads(allowed, visit.Reads(key) && visit.Includes(key, message));

        visit.Open(key);
        visit.Start(key);
        That(!Loads(first), "Nothing before the conversation has loaded");
        visit.Loaded(key, [first]);
        That(Loads(first), "What was opened loads");
        var changed = first with { Pictures = first.Pictures! with { Version = "replacement" } };
        visit.Loaded(key, [changed]);
        That(!Loads(changed), "A replacement cannot load new URLs with the old ID");
        That(!Loads(first with { AccountId = "b" }), "An identical ID and version cannot cross accounts");
        visit.Include(key, first);
        That(!Loads(changed), "A stale expansion does not include the replacement");
        visit.Loaded(key, [first, late]);
        That(Loads(first) && !Loads(late), "Mail that arrives later waits, and the opened message stays allowed");
        visit.Loaded(key, [first, late]);
        That(!Loads(late), "Another refresh does not open it");
        visit.Take(key);
        visit.Start(key);
        visit.Loaded(key, [first, late]);
        That(Loads(first) && !Loads(late), "Rebuilding the same page retains only already opened versions");
        visit.Open(other);
        That(!visit.Includes(key, late), "Neither does opening another conversation");
        visit.Open(key);
        That(Loads(first) && Loads(late), "Opening the conversation again does");

        visit.Loaded(key, [first, late, last]);
        visit.Include(key, late);
        That(!Loads(last), "Unfolding one message includes no other");
        visit.Include(other, last);
        visit.Include(other);
        That(!Loads(last), "Nor does a choice in another conversation");
        visit.Include(key, last);
        That(Loads(last), "Unfolding it does");

        // The list selected this one by itself.
        visit = new();
        visit.Start(key);
        visit.Loaded(key, [first]);
        visit.Loaded(key, [first, late]);
        visit.Include(key);
        That(!visit.Reads(key) && !Loads(first) && !Loads(late), "A quiet selection stays blocked, also after showing its new message");
        visit.Open(key);
        That(Loads(first) && Loads(late), "Opening it includes everything on screen");

        // A full page keeps its own record of the opened conversation while a reply is written.
        visit.Loaded(key, [first, late, last]);
        visit.Cancel();
        That(visit.Includes(key, first) && !visit.Includes(key, last), "A page that stays open gains nothing");
        visit.Start(key);
        That(!visit.Includes(key, first), "A new visit starts empty");
        visit.Loaded(key, [first, late, last]);
        That(visit.Includes(key, first) && !visit.Includes(key, last), "Returning from a reply does not approve new arrivals");
        visit.Open(key);
        That(visit.Includes(key, last), "An explicit reopen permits the current page");
        visit.Start(other);
        That(!visit.Includes(key, first) && !visit.Includes(other, first), "The next conversation inherits nothing");
        return Task.CompletedTask;
    }

    private static Task Inactive()
    {
        ReaderImagePolicy blocked = new(false, false), allowed = new(true, false);
        var request = new PictureRequest();
        That(!request.Sends(allowed, opened: true, active: false) && request.Sends(allowed, opened: true, active: true),
            "An opened message waits for the window and then continues");
        That(!request.Sends(allowed, opened: false, active: true) && !request.Sends(blocked, opened: true, active: true),
            "Coming back opens and allows nothing");
        request.AskOnce();
        That(!request.Sends(blocked, opened: false, active: false) && request.Sends(blocked, opened: false, active: true),
            "Images asked for once wait too, without another click");
        request.End();
        That(!request.Sends(blocked, opened: false, active: true), "Unless the person left the message in the meantime");
        return Task.CompletedTask;
    }

    internal static async Task Native()
    {
        await using var store = await Store.Sample();
        var mail = store.Mail;
        That(await mail.ReaderImages("work") is { Always: true, Formatted: true, Senders: [] }, "New mailboxes show formatting and ordinary images");
        That(await mail.AlwaysLoadImages("work", false) is { Always: false, Formatted: true }, "Opt out of images alone");
        That(await mail.SetFormatted("work", false) is { Always: false, Formatted: false }, "Opt out of formatting separately");
        await store.Restart();
        mail = store.Mail;
        That(await mail.ReaderImages("work") is { Always: false, Formatted: false }, "Both choices survive restart");
        foreach (var other in store.Accounts.Where(a => a.Id != "work"))
            That(await mail.ReaderImages(other.Id) is { Always: true, Formatted: true }, "Other mailboxes keep their defaults");
        That(await mail.RemoveImageSender("work", "nobody@example.org") is { Always: false, Formatted: false, Senders: [] },
            "Removing an unknown sender changes nothing");
        That(await mail.SetFormatted("work", true) is { Always: false, Formatted: true }, "Formatting alone does not allow images");
        // A layout from another version of a message must never load or allow anything.
        var made = Read(Layout((0, "", true))) with { AccountId = "work", Id = "missing" };
        bool answered = true;
        try { await mail.ImagePolicy(made); }
        catch (MailException) { answered = false; }
        That(!answered, "An unknown message has no policy");
        try { await mail.LoadReaderImage(made, 0, true); }
        catch (MailException) { return; }
        That(false, "An unknown message has no image");
    }
}
