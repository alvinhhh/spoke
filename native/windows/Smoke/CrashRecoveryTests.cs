using System.Diagnostics;
using System.Security.Cryptography;
using System.Text.Json;
using static Spoke.Smoke.Expect;

namespace Spoke.Smoke;

internal static class CrashRecoveryTests
{
    private const string Alias = "studio@northwind.example";
    private static readonly Attachment Estimate = new("estimate.txt", "text/plain",
        Convert.ToBase64String("Synthetic estimate: USD 650"u8));
    private sealed record Receipt(string SavedId, Outgoing Queued);

    private static void ReportFailure(string phase, Exception error)
    {
        var code = error is MailException mail ? $" code={mail.Code}" : "";
        if (error is MailException { OpenFailure: not OpenStep.None } open)
            code += $" step={open.OpenFailure} sqlite={open.SqliteCode}";
        Console.Error.WriteLine($"Crash recovery failed phase={phase}{code}");
    }

    // Only the child seeds sample mail. The parent must recover solely from the native store.
    internal static async Task Write(string folder)
    {
        try
        {
            await WriteReceipt(folder);
        }
        catch (MailException error)
        {
            ReportFailure("writer", error);
            throw;
        }
    }

    private static async Task WriteReceipt(string folder)
    {
        var key = Convert.FromBase64String(Console.ReadLine() ?? throw new EndOfStreamException());
        await using var mail = new Mail(await Store.OpenNative(folder, key));
        await mail.Sample();
        var offline = await mail.Compose("work", ComposeMode.New, sender: Alias);
        var saved = await mail.Save(offline with
        {
            Revision = 1, To = "kim@client.example", Cc = "lee@client.example", Bcc = "archive@northwind.example",
            Subject = "Offline notes", Body = "First line\nStill editing."
        });
        var later = await mail.Compose("personal");
        long due = DateTimeOffset.UtcNow.ToUnixTimeSeconds() + 3600;
        var queued = await mail.Queue(later with
        {
            Revision = 1, To = "lee@client.example", Cc = "kim@client.example", Bcc = "copy@harbor.example",
            Subject = "Weekend", Body = "See you Saturday.", Attachments = [Estimate], SendAt = due
        });
        That(queued.DraftId == later.Id && queued.Due == due && !string.IsNullOrWhiteSpace(queued.Ticket),
            "The scheduled send has a ticket for the requested time");
        Console.WriteLine(JsonSerializer.Serialize(new Receipt(saved.Id, queued)));
        Console.ReadLine(); // Keep the store open until killed, or exit on EOF if the parent disappears.
    }

    private static async Task<Receipt> InterruptWriter(string library, string folder, byte[] key, string? previousHost)
    {
        var host = previousHost ?? Environment.ProcessPath ?? throw new InvalidOperationException("Missing smoke host");
        var start = new ProcessStartInfo(host)
        {
            UseShellExecute = false, CreateNoWindow = true, RedirectStandardInput = true, RedirectStandardOutput = true
        };
        if (previousHost == null && Path.GetFileNameWithoutExtension(host).Equals("dotnet", StringComparison.OrdinalIgnoreCase))
            start.ArgumentList.Add(typeof(CrashRecoveryTests).Assembly.Location);
        start.ArgumentList.Add("--crash-writer");
        start.ArgumentList.Add(library);
        start.ArgumentList.Add(folder);
        using var child = Process.Start(start) ?? throw new InvalidOperationException("Could not start smoke writer");
        string? line;
        bool running;
        try
        {
            await child.StandardInput.WriteLineAsync(Convert.ToBase64String(key));
            line = await child.StandardOutput.ReadLineAsync().WaitAsync(TimeSpan.FromSeconds(30));
        }
        finally
        {
            running = !child.HasExited;
            if (running) child.Kill();
            await child.WaitForExitAsync();
        }
        That(running, "The writer must still hold the store open");
        return JsonSerializer.Deserialize<Receipt>(line ?? throw new EndOfStreamException("Writer exited before both writes"))
            ?? throw new InvalidDataException("Missing write receipt");
    }

    internal static async Task Run(string writerLibrary, string? previousHost = null)
    {
        var folder = Directory.CreateTempSubdirectory("spoke-crash-");
        var key = RandomNumberGenerator.GetBytes(32);
        var phase = "writer";
        try
        {
            var receipt = await InterruptWriter(writerLibrary, folder.FullName, key, previousHost);
            phase = "reopen";
            await using var mail = new Mail(await Store.OpenNative(folder.FullName, key));
            phase = "tick";
            await mail.Tick();
            phase = "cached-mail";
            var quote = await mail.Thread(new ThreadKey("work", "quote"));
            That(quote.Any(message => message.Id == "q2" && message.Body.Contains("USD 650")),
                "The corrected quote is still readable offline");
            That((await mail.List(query: "renewal")).Rows.Any(row => row.Key == new ThreadKey("personal", "renewal")),
                "Search still finds the other mailbox's cached mail");
            phase = "drafts";
            That(await mail.Drafts() is { More: false, Rows: [var row] } && row.AccountId == "work" && row.Id == receipt.SavedId,
                "Only the offline draft is editable after recovery");
            phase = "open-draft";
            var saved = await mail.OpenDraft("work", receipt.SavedId);
            That(saved is { Revision: 1, To: "kim@client.example", Cc: "lee@client.example", Bcc: "archive@northwind.example",
                Subject: "Offline notes", Body: "First line\nStill editing." } && await mail.Identity(saved) == Alias,
                "The offline draft retains its sender, recipients and text");
            phase = "outbox";
            var item = (await mail.Outbox()).Single();
            That(item == receipt.Queued && item is { State: "queued", AccountId: "personal", FromPreview: "alex@harbor.example" },
                "Exactly one send retains its original ticket, sender and deadline");
            phase = "undo";
            var restored = await mail.CancelSend(item);
            phase = "recheck";
            That(restored.Id == item.DraftId && (await mail.Outbox()).Length == 0 &&
                await mail.Drafts() is { More: false, Rows.Length: 2 }, "Cancellation returns one draft and empties Outbox");
            phase = "open-restored";
            var reopened = await mail.OpenDraft("personal", item.DraftId);
            That(reopened.Matches(restored) && reopened is { To: "lee@client.example", Cc: "kim@client.example",
                Bcc: "copy@harbor.example", Subject: "Weekend", Body: "See you Saturday." } &&
                await mail.Identity(reopened) == "alex@harbor.example", "The scheduled draft is editable with the original recipients and text");
            That(reopened.Attachments is [var file] && file == Estimate, "The scheduled attachment survived termination and cancellation");
            phase = "recheck-offline";
            That((await mail.OpenDraft("work", receipt.SavedId)).Matches(saved), "Cancellation leaves the offline draft intact");
            phase = "dispose";
        }
        catch (Exception error)
        {
            ReportFailure(phase, error);
            throw;
        }
        finally
        {
            CryptographicOperations.ZeroMemory(key);
            folder.Delete(true);
        }
    }
}
