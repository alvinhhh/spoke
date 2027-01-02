using System.Reflection;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using Microsoft.UI.Dispatching;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Markup;
using Microsoft.UI.Xaml.XamlTypeInfo;

namespace Spoke.Desktop;

// WinUI asks the application about types outside its core, including its own control styles.
// The XAML compiler normally writes this. The app has no XAML files, so it is written here.
internal sealed partial class App : Application, IXamlMetadataProvider
{
    internal static string CopyrightNotice =>
        typeof(App).Assembly.GetCustomAttribute<AssemblyCopyrightAttribute>()!.Copyright;

    private Window? window;
    // Created on first use, because WinUI can ask while the base constructor is still running.
    private XamlControlsXamlMetaDataProvider? controls;
    private XamlControlsXamlMetaDataProvider Controls => controls ??= new();

    public IXamlType GetXamlType(Type type) => Controls.GetXamlType(type);
    public IXamlType GetXamlType(string fullName) => Controls.GetXamlType(fullName);
    public XmlnsDefinition[] GetXmlnsDefinitions() => Controls.GetXmlnsDefinitions();

    internal static Action? AfterExit;

    [STAThread]
    private static void Main()
    {
        RunDesktop();
        // Setup takes the same two instance locks. Release them before opening the verified installer.
        AfterExit?.Invoke();
    }

    private static void RunDesktop()
    {
#if !SPOKE_BENCHMARK && !SPOKE_SAMPLE
        // Earlier versions opened fictional mail with this switch. This program has none, and connected mail must not open in its place.
        if (Environment.GetCommandLineArgs().Contains("--sample"))
        {
            Environment.ExitCode = 2;
            return;
        }
#endif
#if SPOKE_BENCHMARK
        BenchmarkRun.Entered = BenchmarkClock.Now;
        using var mutex = new Mutex(true, @"Local\SpokeMail.Benchmark", out bool first);
#else
        using var mutex = new Mutex(true, @"Local\SpokeMail.Desktop", out bool first);
        if (!first) return;
        // The same profile and installed files are shared by remote desktop sessions.
        using var identity = System.Security.Principal.WindowsIdentity.GetCurrent();
        using var profileMutex = new Mutex(true, $@"Global\SpokeMail.Desktop.{identity.User!.Value}", out first);
#endif
        if (!first) return;
        NativeLibrary.SetDllImportResolver(typeof(Mail).Assembly, (name, _, _) =>
            name == "spoke" ? NativeLibrary.Load(Path.Combine(AppContext.BaseDirectory, "spoke.dll")) : 0);
#if SPOKE_BENCHMARK
        if (!BenchmarkRun.Read(Environment.GetCommandLineArgs()[1..])) return;
        AppDomain.CurrentDomain.UnhandledException += (_, args) =>
            BenchmarkRun.Fault("runtime", args.ExceptionObject as Exception);
#endif
        WinRT.ComWrappersSupport.InitializeComWrappers();
        Start(context =>
        {
            SynchronizationContext.SetSynchronizationContext(
                new DispatcherQueueSynchronizationContext(DispatcherQueue.GetForCurrentThread()));
            _ = new App();
        });
    }

    protected override void OnLaunched(LaunchActivatedEventArgs args)
    {
#if SPOKE_BENCHMARK
        // Record callback failures without marking a failed launch handled.
        UnhandledException += (_, args) => BenchmarkRun.Fault("WinUI", args.Exception);
#endif
        Theme.Apply(Resources);
#if SPOKE_BENCHMARK
        OpenWorkspace(BenchmarkRun.Current.Root);
#else
        var local = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
        var root = Path.Combine(local, "SpokeMail");
        // Both the installed and portable app must finish review before opening any profile or notification.
        var hash = typeof(App).Assembly.GetCustomAttributes<AssemblyMetadataAttribute>()
            .SingleOrDefault(a => a.Key == "BundledNoticesHash")?.Value;
        var terms = MicrosoftTerms.Load(Path.Combine(AppContext.BaseDirectory, "ThirdPartyNotices.txt"), hash, root);
        if (terms?.Accepted == true) OpenWorkspace(root);
        else
        {
            window = new TermsWindow(terms, () => OpenWorkspace(root));
            window.Activate();
        }
#endif
    }

    private void OpenWorkspace(string root)
    {
#if SPOKE_BENCHMARK
        IAlertPort? notifications = null;
#else
        var notifications = new WindowsAlerts(root);
#endif
        // Fictional mail belongs to the two test programs, which open nothing else. No switch or control leads there.
#if SPOKE_BENCHMARK || SPOKE_SAMPLE
        const bool sample = true;
#else
        const bool sample = false;
#endif
        window = new Workspace(new Vault(root,
            (data, purpose) => ProtectedData.Protect(data, purpose, DataProtectionScope.CurrentUser),
            (data, purpose) => ProtectedData.Unprotect(data, purpose, DataProtectionScope.CurrentUser)),
            notifications, sample);
#if !SPOKE_BENCHMARK
        // The COM launch switch is only a signal to ask the SDK for activation data.
        if (Environment.GetCommandLineArgs() is [_, "----AppNotificationActivated:"]) _ = notifications.ReadLaunch();
#endif
        var icon = Path.Combine(AppContext.BaseDirectory, "Spoke.ico");
        if (File.Exists(icon)) window.AppWindow.SetIcon(icon);
        if (AppWindowTitleBar.IsCustomizationSupported())
            window.AppWindow.TitleBar.PreferredTheme = TitleBarTheme.UseDefaultAppMode;
        window.Activate();
    }
}
