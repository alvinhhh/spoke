using System.Net.NetworkInformation;
using Microsoft.UI.Dispatching;
using Microsoft.UI.Xaml;
using NetworkInformation = Windows.Networking.Connectivity.NetworkInformation;

namespace Spoke.Desktop;

// The adapter's name in Windows tells Wi-Fi from a virtual network. It stays on this PC.
internal sealed record PairNetwork(string Address, string Adapter);

// No listener survives a change of network, even if the next network assigns
// the same IP address. A new panel requires a new choice and confirmation.
internal sealed class PairingHost : IAsyncDisposable
{
    private readonly Window window;
    private readonly DispatcherQueue dispatcher;
    private readonly PairingSession session;
    private readonly PairingWindow watch;

    internal Mail.PairingClient Client => session.Client;
    internal CancellationToken Token => session.Token;
    internal bool Stopped => Token.IsCancellationRequested;
    internal event Action? Stopping;

    internal PairingHost(Window window, Mail mail)
    {
        this.window = window;
        dispatcher = window.DispatcherQueue;
        session = new(mail, Addresses, WindowsWriter.Generate);
        watch = new(window, Stop);
        NetworkInformation.NetworkStatusChanged += NetworkChanged;
        NetworkChange.NetworkAddressChanged += AddressChanged;
        window.Activated += Activated;
    }

    private static async Task<string[]> Addresses() => [.. (await Networks()).Select(n => n.Address)];

    // Those with a gateway come first. The adapters of virtual machines usually have none.
    internal static Task<PairNetwork[]> Networks() => Task.Run(() =>
        NetworkInterface.GetAllNetworkInterfaces()
            .Where(n => n.OperationalStatus == OperationalStatus.Up &&
                        n.NetworkInterfaceType is NetworkInterfaceType.Wireless80211 or NetworkInterfaceType.Ethernet)
            .Select(n => (n.Name, Properties: n.GetIPProperties()))
            .SelectMany(n => n.Properties.UnicastAddresses
                .Where(u => u.DuplicateAddressDetectionState == DuplicateAddressDetectionState.Preferred &&
                            PairingSession.PrivateAddress(u.Address))
                .Select(u => (Network: new PairNetwork(u.Address.ToString(), n.Name), Routed: n.Properties.GatewayAddresses.Count > 0)))
            .GroupBy(n => n.Network.Address, StringComparer.Ordinal).Where(g => g.Count() == 1).Select(g => g.Single())
            .OrderByDescending(n => n.Routed).ThenBy(n => n.Network.Address, StringComparer.Ordinal)
            .Select(n => n.Network).ToArray());

    // The panel rechecks the model immediately before Start. Do not await
    // anything here before the session registers this attempt for cancellation.
    internal Task<PairStatus> Start(string ip, bool trusted)
    {
        Token.ThrowIfCancellationRequested();
        if (!watch.Watch()) throw new MailException("session");
        return session.Start(ip, trusted);
    }

    internal Task StopListening() => session.StopListening();
    internal Task Generate(PairPrompt prompt) => session.Generate(prompt);
    internal void Observe(PairPoll poll) => session.Observe(poll);
    internal bool CancelWriting(string promptId) => session.CancelWriting(promptId);

    private void Activated(object sender, WindowActivatedEventArgs e)
    {
        if (e.WindowActivationState == WindowActivationState.Deactivated) Stop();
    }

    private void NetworkChanged(object sender) => Stop();
    private void AddressChanged(object? sender, EventArgs e) => Stop();

    internal void Stop()
    {
        if (Stopped) return;
        // Start cancellation here, even if the UI thread is blocked. DisposeAsync
        // observes the same task before the engine can be closed or reopened.
        ClosePanel();
        dispatcher.TryEnqueue(DispatcherQueuePriority.High, () => Stopping?.Invoke());
    }

    internal void ClosePanel() => _ = session.DisposeAsync().AsTask();

    public async ValueTask DisposeAsync()
    {
        watch.Dispose();
        window.Activated -= Activated;
        NetworkChange.NetworkAddressChanged -= AddressChanged;
        NetworkInformation.NetworkStatusChanged -= NetworkChanged;
        await session.DisposeAsync();
    }
}
