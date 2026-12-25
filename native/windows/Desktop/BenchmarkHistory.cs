#if SPOKE_BENCHMARK
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Automation.Provider;
using Microsoft.UI.Xaml.Controls;

namespace Spoke.Desktop;

internal sealed partial class Workspace
{
    private sealed partial class Benchmark
    {
        // Drive the same patterns as an accessibility client. The smoke test's last
        // conversation is long enough to need two pages of earlier mail.
        private static async Task ExerciseHistory(History history, Message[] expected)
        {
            static T Pattern<T>(Button button, PatternInterface type) where T : class
            {
                var peer = FrameworkElementAutomationPeer.FromElement(button) ??
                    FrameworkElementAutomationPeer.CreatePeerForElement(button);
                return peer?.GetPattern(type) as T ?? throw new BenchmarkStop("A reader button has no automation pattern.");
            }

            static async Task Changed(Func<bool> ready)
            {
                long until = BenchmarkClock.Now + 5_000_000_000;
                while (!ready())
                {
                    if (BenchmarkClock.Now > until) throw new BenchmarkStop("A reader disclosure did not respond.");
                    await Task.Delay(10);
                }
            }

            var section = Pattern<IExpandCollapseProvider>(history.Toggle, PatternInterface.ExpandCollapse);
            if (section.ExpandCollapseState != ExpandCollapseState.Collapsed || expected.Length <= 20)
                throw new BenchmarkStop("The history should be folded and have more than one page.");
            section.Expand();
            await Changed(() => history.Rows.Length == 20);
            if (section.ExpandCollapseState != ExpandCollapseState.Expanded ||
                !history.Rows.Select(row => row.Message.Id).SequenceEqual(expected.TakeLast(20).Select(m => m.Id)))
                throw new BenchmarkStop("The most recent page of history is out of order.");

            var more = history.Children.OfType<Button>().Single(button => button != history.Toggle);
            Pattern<IInvokeProvider>(more, PatternInterface.Invoke).Invoke();
            await Changed(() => history.Rows.Length == expected.Length);
            var rows = history.Rows;
            if (!rows.Select(row => row.Message.Id).SequenceEqual(expected.Select(m => m.Id)) ||
                rows.Any(row => row.Fold is not { Expanded: false }))
                throw new BenchmarkStop("The additional rows of history are missing or out of order.");

            var oldest = rows[0];
            var message = Pattern<IExpandCollapseProvider>(oldest.Fold!, PatternInterface.ExpandCollapse);
            message.Expand();
            await Changed(() => oldest.Fold!.Expanded && BodyBlock(oldest) != null);
            if (Body(oldest) != Plain(expected[0].Body))
                throw new BenchmarkStop("The older message does not show its original body.");
            message.Collapse();
            await Changed(() => !oldest.Fold!.Expanded && BodyBlock(oldest) == null);
            section.Collapse();
            await Changed(() => history.Rows.Length == 0);
            if (section.ExpandCollapseState != ExpandCollapseState.Collapsed)
                throw new BenchmarkStop("The collapsed state is unavailable to accessibility clients.");
        }
    }
}
#endif
