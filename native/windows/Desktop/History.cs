using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Automation.Provider;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

// The older messages of a long conversation. They stay folded until someone asks for them, and only what is asked for is built.
internal sealed partial class Workspace
{
    // One message of the open conversation. An older one has a button on top that opens and closes it.
    private enum ReadingLink { None, Earlier, Latest }

    private sealed partial class Letter(Message message, Disclosure? fold = null) : StackPanel
    {
        public Message Message { get; set; } = message;
        public Disclosure? Fold { get; } = fold;
        public bool DetailsExpanded { get; set; }
        public ReplyControls? Actions { get; set; }
        // Selectable text, inline pictures or a formatted layout.
        public FrameworkElement? Body { get; set; }
        public LetterPictures? Pictures { get; set; }
        public Func<MessageLoadReason, Task>? RefreshHtml { get; set; }
        public MatchRange? Highlight { get; set; }
        // A search links the matching disclosure and the latest message in both directions.
        public (ReadingLink Kind, Flow Line, Button Jump)? Navigation { get; set; }
    }

    // Stands for all messages above those shown in full. All state is here, so it goes when the reader is cleared.
    private sealed partial class History : StackPanel
    {
        private const int Batch = 20;
        private readonly Workspace app;
        private Button? more;
        private string? summary;

        // Oldest first, with or without a row.
        public Message[] Earlier { get; private set; } = [];
        private Message? match;
        public Disclosure Toggle { get; } = new();
        // The newest of them that were asked for, oldest first. Empty while the history is closed.
        public Letter[] Rows => [.. Children.OfType<Letter>()];

        public History(Workspace app)
        {
            this.app = app;
            Toggle.Click += (_, _) =>
            {
                Toggle.Expanded = !Toggle.Expanded;
                Reveal(Batch);
            };
        }

        private Button MoreButton()
        {
            var button = new Button { Style = Theme.Get<Style>(Theme.Subtle), Margin = new(-12, 0, 0, 0) };
            button.Click += (_, _) =>
            {
                bool focused = button.FocusState != FocusState.Unfocused;
                Reveal(Rows.Length + Batch);
                // After the last batch the button is gone, and the oldest message is in its place.
                if (focused && !Children.Contains(button) && Rows is [{ Fold: Disclosure first }, ..]) app.Enter(first);
            };
            return button;
        }

        // Rows that are out stay out, also when older mail arrives above them.
        public void Update(Message[] earlier, Message? found)
        {
            match = found;
            Earlier = earlier;
            if (!Toggle.Expanded)
            {
                Reveal(Batch);
                return;
            }
            var known = Rows.Select(r => r.Message.Id).ToHashSet();
            int first = Array.FindIndex(earlier, m => known.Contains(m.Id));
            Reveal(first < 0 ? Batch : earlier.Length - first);
        }

        // The group may have closed since the search opened this message.
        public Letter? ReachMatch()
        {
            if (match == null) return null;
            int at = Array.IndexOf(Earlier, match);
            if (at < 0) return null;
            Toggle.Expanded = true;
            Reveal(Math.Max(Batch, Earlier.Length - at));
            return Rows.FirstOrDefault(r => r.Navigation != null);
        }

        private void Reveal(int count)
        {
            int hidden = Toggle.Expanded ? Math.Max(0, Earlier.Length - count) : Earlier.Length;
            var label = Earlier.Length == 1 ? "1 earlier message" : $"{Earlier.Length} earlier messages";
            var inside = Inside(Earlier);
            string spoken = Spoken(label, inside);
            if (summary != spoken)
            {
                Toggle.Show(inside.Length == 0 ? Theme.Text(label) : Line(Theme.Text(label), Note(inside)), spoken);
                summary = spoken;
            }

            var next = new List<UIElement> { Toggle };
            if (!Toggle.Expanded)
            {
                Put(this, next);
                return;
            }
            if (hidden > 0)
            {
                label = $"Show {Math.Min(Batch, hidden)} more";
                inside = string.Join(" · ", new[] { $"{hidden} not shown", Inside(Earlier[..hidden]) }.Where(s => s.Length > 0));
                more ??= MoreButton();
                more.Content = Line(Theme.Text(label), Note(inside));
                AutomationProperties.SetName(more, Spoken(label, inside));
                next.Add(more);
            }
            var rows = Rows.ToDictionary(r => r.Message.Id);
            foreach (var message in Earlier[hidden..])
            {
                if (!rows.TryGetValue(message.Id, out var row)) row = app.Folded(message);
                else if (!Same(row.Message, message)) app.RefreshFolded(row, message);
                app.LinkMessages(row, message == match ? ReadingLink.Earlier : ReadingLink.None);
                next.Add(row);
            }
            Put(this, next);
        }

        // What a closed control must not keep to itself.
        private static string Inside(Message[] messages)
        {
            int unread = 0, files = 0;
            foreach (var message in messages)
            {
                if (message.Unread) unread++;
                files += message.Attachments.Length;
            }
            if (unread == 0) return Files(files);
            return files == 0 ? $"{unread} unread" : $"{unread} unread · {Files(files)}";
        }

        private static TextBlock Note(string text)
        {
            var note = Theme.Text(text, Theme.Secondary);
            note.VerticalAlignment = VerticalAlignment.Center;
            return note;
        }

        private static string Spoken(string label, string inside) => inside.Length == 0 ? label : label + ", " + inside.Replace(" · ", ", ");
    }

    // A quiet button over the whole width. Screen readers hear whether it is expanded.
    private sealed partial class Disclosure : Button
    {
        private readonly FontIcon mark = new() { FontSize = 12, Width = 12, VerticalAlignment = VerticalAlignment.Center };
        private readonly Grid face = new() { ColumnSpacing = 12 };
        private bool expanded;

        public Disclosure()
        {
            Style = Theme.Get<Style>(Theme.Subtle);
            HorizontalAlignment = HorizontalContentAlignment = HorizontalAlignment.Stretch;
            // The mark lines up with the text around it.
            Margin = new(-12, 0, -12, 0);
            MinHeight = 40;
            AutomationProperties.SetAccessibilityView(mark, AccessibilityView.Raw);
            face.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            face.ColumnDefinitions.Add(new());
            Place(face, mark, 0);
            Content = face;
            Point();
        }

        public bool Expanded
        {
            get => expanded;
            set
            {
                if (expanded == value) return;
                var before = State;
                expanded = value;
                Point();
                FrameworkElementAutomationPeer.FromElement(this)?.RaisePropertyChangedEvent(
                    ExpandCollapsePatternIdentifiers.ExpandCollapseStateProperty, before, State);
            }
        }

        private ExpandCollapseState State => expanded ? ExpandCollapseState.Expanded : ExpandCollapseState.Collapsed;

        private void Point() => mark.Glyph = expanded ? "\uE70D" : "\uE76C";

        public void Show(FrameworkElement label, string spoken)
        {
            while (face.Children.Count > 1) face.Children.RemoveAt(1);
            Place(face, label, 0, 1);
            AutomationProperties.SetName(this, spoken);
        }

        public void ShowIconOnly(string label)
        {
            face.ColumnSpacing = 0;
            Margin = new(0);
            Padding = new(8, 0, 8, 0);
            Width = MinHeight = 28;
            VerticalAlignment = VerticalAlignment.Top;
            Workspace.Name(this, label, "");
        }

        protected override AutomationPeer OnCreateAutomationPeer() => new Peer(this);

        private sealed partial class Peer(Disclosure owner) : ButtonAutomationPeer(owner), IExpandCollapseProvider
        {
            private Disclosure Button => (Disclosure)Owner;
            public ExpandCollapseState ExpandCollapseState => Button.State;
            public void Expand() { if (!Button.Expanded) Invoke(); }
            public void Collapse() { if (Button.Expanded) Invoke(); }
            protected override object GetPatternCore(PatternInterface pattern) =>
                pattern == PatternInterface.ExpandCollapse ? this : base.GetPatternCore(pattern);
        }
    }

    private Letter Folded(Message message)
    {
        var fold = new Disclosure();
        AutomationProperties.SetHeadingLevel(fold, AutomationHeadingLevel.Level2);
        var row = new Letter(message, fold) { Spacing = 4 };
        row.Children.Add(fold);
        fold.Click += (_, _) =>
        {
            fold.Expanded = !fold.Expanded;
            if (fold.Expanded) viewed.Include(new(row.Message.AccountId, row.Message.ThreadId), row.Message);
            Draw(row);
            if (fold.Expanded) RefreshOpenedHtml(row, expanded: true);
        };
        Draw(row);
        return row;
    }

    private static bool SameDetails(Message previous, Message current)
    {
        // A load action and its errors belong to one version of an incomplete message.
        if (previous.Revision != current.Revision && current.Labels.Contains("spoke:body-unavailable")) return false;
        static IEnumerable<string> Labels(Message message) =>
            message.Labels.Where(label => label is not ("UNREAD" or "STARRED"));
        return Same(previous with
        {
            Revision = current.Revision, Unread = current.Unread, Starred = current.Starred, Labels = current.Labels
        }, current) && Labels(previous).SequenceEqual(Labels(current));
    }

    private void RefreshFolded(Letter row, Message message)
    {
        var keepDetails = row.Fold is { Expanded: true } && SameDetails(row.Message, message);
        row.Message = message;
        Draw(row, keepDetails);
    }

    // Refreshing a timestamp or flag must not remove focused controls in the body.
    private void Draw(Letter row, bool keepDetails = false)
    {
        if (row.Fold is not Disclosure fold) return;
        var message = row.Message;
        if (!keepDetails)
        {
            row.Body = null;
            row.Pictures = null;
            row.RefreshHtml = null;
            row.Highlight = null;
            // Leave the navigation beside the heading even when the message folds away.
            int keep = row.Navigation == null ? 1 : 2;
            while (row.Children.Count > keep) row.Children.RemoveAt(row.Children.Count - 1);
        }
        var time = (message.Unread ? "Unread · " : "") + Soon(message.At);
        var spoken = new List<string> { fold.Expanded ? Sender(message) : Flat(message.SenderName) is { Length: > 0 } name ? name : message.From };
        if (message.Unread) spoken.Add("Unread");
        spoken.Add(When(message.At));
        row.Margin = new(0, 0, 0, fold.Expanded ? 16 : 0);
        if (fold.Expanded)
        {
            var head = Head(message, time);
            // The button is the heading already.
            AutomationProperties.SetHeadingLevel(head.Children[0], AutomationHeadingLevel.None);
            fold.Show(head, string.Join(", ", spoken));
            if (!keepDetails)
                foreach (var part in Details(row)) row.Children.Add(part);
            return;
        }

        var from = Theme.Text(spoken[0]);
        if (message.Unread) from.FontWeight = FontWeights.SemiBold;
        string start = Excerpt(message.Body), files = Files(message.Attachments.Length);
        var preview = Theme.Text(start, Theme.Secondary);
        from.TextWrapping = preview.TextWrapping = TextWrapping.NoWrap;
        var lines = new Grid { ColumnSpacing = 12, RowSpacing = 2 };
        lines.ColumnDefinitions.Add(new());
        lines.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        lines.RowDefinitions.Add(new() { Height = GridLength.Auto });
        lines.RowDefinitions.Add(new() { Height = GridLength.Auto });
        Place(lines, from, 0);
        Place(lines, Theme.Text(time, Theme.Secondary), 0, 1);
        Place(lines, preview, 1, 0, files.Length > 0 ? 1 : 2);
        if (files.Length > 0)
        {
            Place(lines, Theme.Text(files, Theme.Secondary), 1, 1);
            spoken.Add(files + ": " + string.Join(", ", message.Attachments.Select(a => a.Name)));
        }
        if (start.Length > 0) spoken.Add(start);
        fold.Show(lines, string.Join(", ", spoken));
    }

    private static string Files(int count) => count switch { 0 => "", 1 => "1 attachment", _ => $"{count} attachments" };

    // Enough of the text for one line, without reading a long one to its end.
    private static string Excerpt(string body)
    {
        int end = Math.Min(body.Length, 300);
        if (end < body.Length && char.IsHighSurrogate(body[end - 1])) end--;
        return string.Join(' ', body[..end].Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries));
    }

    // Records compare their arrays by identity, and every read of a conversation makes new ones.
    private static bool Same(Message a, Message b)
    {
        static bool Equal<T>(T[]? a, T[]? b) => (a ?? []).SequenceEqual(b ?? []);
        return a with
        {
            References = b.References, To = b.To, Cc = b.Cc, Bcc = b.Bcc, Labels = b.Labels,
            Attachments = b.Attachments, AttachmentInfo = b.AttachmentInfo, BodyRuns = b.BodyRuns
        } == b && Equal(a.References, b.References) && Equal(a.To, b.To) && Equal(a.Cc, b.Cc) && Equal(a.Bcc, b.Bcc) &&
            Equal(a.Labels, b.Labels) && Equal(a.Attachments, b.Attachments) &&
            Equal(a.AttachmentInfo, b.AttachmentInfo) && Equal(a.BodyRuns, b.BodyRuns);
    }

    // What stays is never taken out, which would drop the focus or a text selection.
    private static void Put(StackPanel panel, List<UIElement> next)
    {
        var children = panel.Children;
        if (children.Count == 0)
        {
            foreach (var child in next) children.Add(child);
            return;
        }
        Listing.Update(children, next, e => e, (_, _) => true);
    }
}
