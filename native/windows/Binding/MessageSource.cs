using System.Text.Json;
using System.Text.Json.Serialization;

namespace Spoke;

// The apps the engine recognizes in a message's own headers. Any sender can set those, so this never says who wrote the text.
public enum SendingApp { Claude, ChatGpt, Codex, AppleMail, Outlook, Thunderbird }

// Only the exact wire names count. Anything else reads as no app, and the message still opens.
internal sealed class SendingAppConverter : JsonConverter<SendingApp?>
{
    private static readonly (SendingApp App, string Name)[] Known =
    [
        (SendingApp.Claude, "claude"), (SendingApp.ChatGpt, "chatGpt"), (SendingApp.Codex, "codex"),
        (SendingApp.AppleMail, "appleMail"), (SendingApp.Outlook, "outlook"), (SendingApp.Thunderbird, "thunderbird")
    ];

    public override SendingApp? Read(ref Utf8JsonReader reader, Type type, JsonSerializerOptions options)
    {
        // The engine never escapes these names, and comparing a broken escape would throw.
        if (reader.TokenType == JsonTokenType.String && !reader.ValueIsEscaped)
            foreach (var (app, name) in Known)
                if (reader.ValueTextEquals(name)) return app;
        reader.Skip();
        return null;
    }

    public override void Write(Utf8JsonWriter writer, SendingApp? value, JsonSerializerOptions options)
    {
        foreach (var (app, name) in Known)
            if (app == value)
            {
                writer.WriteStringValue(name);
                return;
            }
        writer.WriteNullValue();
    }
}

public static class MessageSource
{
    // Two separate header claims. Keep them apart, so neither reads as an explanation of the other.
    public static IEnumerable<string> SourceNotes(this Message message)
    {
        var app = message.SentWith switch
        {
            SendingApp.Claude => "Claude",
            SendingApp.ChatGpt => "ChatGPT",
            SendingApp.Codex => "Codex",
            SendingApp.AppleMail => "Apple Mail",
            SendingApp.Outlook => "Outlook",
            SendingApp.Thunderbird => "Thunderbird",
            _ => null
        };
        if (app != null) yield return "Reported mail app · " + app;
        if (message.AutoSubmitted) yield return "Automated message";
    }
}
