"""Source checks for the Windows sign-in page, Settings and the sample test program."""

import hashlib
import re
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path


DESKTOP = Path(__file__).resolve().parents[1] / "native/windows/Desktop"
ACCESS = "Spoke reads, organizes and sends mail, and keeps a copy on this device."


def between(text, start, end):
    return text.split(start, 1)[1].split(end, 1)[0]


class WindowsSetupTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.setup = (DESKTOP / "Setup.cs").read_text(encoding="utf-8")
        cls.settings = (DESKTOP / "Settings.cs").read_text(encoding="utf-8")
        cls.welcome = cls.setup.split("private void Welcome()", 1)[1]
        cls.form = between(cls.setup, "AccountForm(Action? cancel = null,", "return (choices, waiting, address);")
        cls.frame = between(cls.setup, 'private const string WelcomeXaml = """', '""";')
        cls.button = between(cls.setup, 'const string palette = """', '""";')
        cls.mailbox = between(
            cls.settings, "private async Task<Expander> MailboxSettings(", "private StackPanel Connections()"
        )
        cls.connections = cls.settings.split("private StackPanel Connections()", 1)[1]
        cls.app = (DESKTOP / "App.cs").read_text(encoding="utf-8")
        cls.workspace = (DESKTOP / "Workspace.cs").read_text(encoding="utf-8")
        cls.desktop_test = (DESKTOP.parent / "test-desktop.ps1").read_text(encoding="utf-8")
        cls.run_script = (DESKTOP.parent / "run.ps1").read_text(encoding="utf-8")
        cls.build_script = (DESKTOP.parent / "build.ps1").read_text(encoding="utf-8")
        cls.project = (DESKTOP / "Spoke.Desktop.csproj").read_text(encoding="utf-8")
        cls.theme = (DESKTOP / "Theme.cs").read_text(encoding="utf-8")

    def test_installer_and_app_display_the_same_copyright_notice(self):
        copyright_notice = ET.fromstring(self.project).findtext(".//Copyright")
        self.assertEqual(copyright_notice, "Copyright © 2026 Spoke contributors")
        setup = (DESKTOP.parent / "installer/direct/setup.nsi").read_text(encoding="utf-8")
        self.assertIn(f'VIAddVersionKey "LegalCopyright" "{copyright_notice}"', setup)
        self.assertIn("GetCustomAttribute<AssemblyCopyrightAttribute>()", self.app)
        self.assertIn("App.CopyrightNotice", self.settings)
        self.assertIn("App.CopyrightNotice", (DESKTOP / "Notices.cs").read_text(encoding="utf-8"))

    def test_configured_providers_are_outlined_peers(self):
        for provider, label, mark in (("Gmail", "Google", "GoogleSignIn.png"), ("Graph", "Microsoft", "Microsoft.svg")):
            self.assertIn(f"if (route.Offers(Provider.{provider}, all))", self.form)
            self.assertIn(f'Option("Sign in with {label}"', self.form)
            self.assertIn(f'Art("{mark}", 20)', self.form)
            self.assertIn(f"SignIn(Provider.{provider}, email: route.Email)", self.form)
        self.assertIn('if (route.Manual)', self.form)
        self.assertIn('Option("Use IMAP or POP3", "I", envelope, () => Servers(route), browser: false)', self.form)
        self.assertEqual(self.form.count("Option("), 4)
        option = between(self.form, "Button Option(", "void Providers(")
        self.assertIn("button.Resources = Theme.Outline();", option)
        self.assertIn("button.MinHeight = 46;", option)
        self.assertIn("button.AccessKey = key;", option)
        # Every theme has its own outline. High Contrast keeps the system button.
        outline = between(self.theme, "private const string OutlineXaml", '""";')
        for theme in ('x:Key="Light"', 'x:Key="Dark"', '<ResourceDictionary x:Key="HighContrast" />'):
            self.assertIn(theme, outline)
        for state in ("ButtonBorderBrush", "ButtonBorderBrushPointerOver", "ButtonBackgroundPointerOver"):
            self.assertEqual(outline.count(f'x:Key="{state}"'), 2, state)

    def test_intro_precedes_the_same_focused_form_and_returns_on_back(self):
        frame = ET.fromstring(self.frame)
        name = "{http://schemas.microsoft.com/winfx/2006/xaml}Name"
        parts = {item.get(name): item for item in frame.iter() if item.get(name)}
        self.assertEqual([item.get(name) for item in parts["Form"]], ["Wordmark", "Intro"])
        title = parts["Headline"]
        self.assertEqual(title.get("TextAlignment"), "Left")
        self.assertEqual(title.get("AutomationProperties.HeadingLevel"), "Level1")
        self.assertEqual(title.get("AutomationProperties.Name"), "Set up email.")
        self.assertEqual("".join(item.get("Text", " ") for item in title), title.get("AutomationProperties.Name"))
        self.assertEqual(title[-1].get("Foreground"), "{ThemeResource WelcomePeriod}")
        self.assertIs(parts["Intro"][1], parts["Services"])
        self.assertIn('page.FindName("Services")).Text = AccountSetup.SupportedMail(Accounts.Configured);', self.welcome)
        self.assertIn('AccountForm(intro: intro)', self.welcome)
        self.assertIn('form.Children.Add(fields);', self.welcome)
        self.assertIn('StartPage("Sign in", page, double.PositiveInfinity, address)', self.welcome)
        self.assertIn("intro.Visibility = Visibility.Collapsed", self.form.split("void Providers(", 1)[1])
        self.assertIn("intro.Visibility = Visibility.Visible", between(self.form, "void Back()", "async Task Servers("))
        self.assertIn("Enter(address);", between(self.form, "void Back()", "async Task Servers("))

    def test_the_illustration_yields_space_to_sign_in(self):
        self.assertIn('IsHitTestVisible="False" AutomationProperties.AccessibilityView="Raw"', self.frame)
        self.assertIn("AutomationProperties.SetAccessibilityView(image, AccessibilityView.Raw)", self.setup)
        self.assertIn('desktop.Child ??= Screen("mac-inbox-dark.png"', self.welcome)
        self.assertIn('phone.Child ??= Screen("android-thread-dark.png"', self.welcome)
        self.assertEqual([rotation.get("Angle") for rotation in ET.fromstring(self.frame).findall(".//{*}RotateTransform")],
                         ["-4.6", "6"])
        self.assertIn("preview.Clip = new RectangleGeometry", self.welcome)
        self.assertEqual(self.frame.count("<LinearGradientBrush "), 2)
        self.assertIn("Math.Min(406 * scale", self.welcome)
        self.assertIn("height - form.ActualHeight", self.welcome)
        self.assertIn("bool stack = room && !side", self.welcome)
        self.assertIn("preview.Visibility = Shown(side || stack)", self.welcome)
        self.assertNotIn("form.Visibility", self.welcome)
        self.assertNotIn("HelpLinks(", self.welcome)
        # Nothing about builds, registration or what is missing.
        for word in ("unavailable", "build", "registered for", "client", "Connect a mailbox"):
            self.assertNotIn(word, re.sub(r"//.*", "", self.welcome), word)

    def test_provider_marks_are_the_published_files(self):
        marks = {
            "GoogleSignIn.png": "d1ce9c2af0b10a7333abc99bc706f9a6a199e5b65bf3e3009624f076b8638e6a",
            "Microsoft.svg": "929f48f88c8ca7f3f5d294be47ec4caf51acc28ac25340c19a903125d7ecd84a",
        }
        for name, digest in marks.items():
            mark = DESKTOP.parent / "Resources" / name
            self.assertEqual(hashlib.sha256(mark.read_bytes()).hexdigest(), digest, name)
            # The name in the program is the one the page asks for.
            self.assertIn(f'<EmbeddedResource Include="../Resources/{name}" LogicalName="Spoke.{name}" />', self.project)
            self.assertIn(f'Art("{name}", 20)', self.form)
        self.assertIn('GetManifestResourceStream("Spoke." + file)', self.setup)

    def test_sign_in_art_is_embedded_with_the_name_used_by_the_page(self):
        for path in ("assets/icon.svg", ".github/readme/mac-inbox-dark.png", ".github/readme/android-thread-dark.png"):
            art = DESKTOP / "../../.." / path
            self.assertTrue(art.is_file(), path)
            self.assertIn(f'<EmbeddedResource Include="../../../{path}" LogicalName="Spoke.{art.name}" />', self.project)
            self.assertIn(f'"{art.name}"', self.welcome)
        self.assertNotIn("WelcomeLetter.png", self.project + self.setup)

    def test_setup_and_recovery_offer_real_mailboxes_only(self):
        self.assertNotIn("sample", self.setup.lower())
        self.assertNotRegex(self.setup, r"\bOpen\(")
        self.assertNotIn("sample inbox", self.connections.split("return section;", 1)[1].lower())
        for source in (self.setup, self.settings, self.workspace):
            self.assertNotIn("Try sample inbox", source)
            self.assertNotIn("Leave the sample inbox", source)
            self.assertNotRegex(source, r"\bOpen\((true|false)\)")

    def test_only_a_test_program_opens_sample_mail(self):
        # The app people install is built without the symbol and has no fictional mail.
        self.assertIn(
            "#if SPOKE_BENCHMARK || SPOKE_SAMPLE\n        const bool sample = true;\n#else\n"
            "        const bool sample = false;\n#endif\n",
            self.app,
        )
        self.assertIn("notifications, sample);", self.app)
        # The window keeps what the program was built with.
        self.assertIn("private readonly bool sample;", self.workspace)
        self.assertEqual(len(re.findall(r"Session\.Open\(", self.workspace)), 1)
        self.assertIn("await Session.Open(vault, sample);", self.workspace)
        for source in DESKTOP.parent.glob("Binding/*.cs"):
            self.assertNotIn("sample-mode", source.read_text(encoding="utf-8"), source.name)
        self.assertEqual(self.project.count("SPOKE_SAMPLE"), 1)
        sample = between(self.project, "<PropertyGroup Condition=\"'$(SpokeSample)' == 'true'\">", "</PropertyGroup>")
        self.assertIn("<DefineConstants>$(DefineConstants);SPOKE_SAMPLE</DefineConstants>", sample)
        # Another name, so the package checks and the installer refuse it.
        self.assertIn("<AssemblyName>SpokeSample</AssemblyName>", sample)
        self.assertIn("|Sample)", (DESKTOP.parent / "installer/package.ps1").read_text(encoding="utf-8"))
        # Only the explicit switch of the build script asks for it, and nothing is packaged then.
        self.assertEqual(self.build_script.count("SpokeSample=true"), 1)
        self.assertIn("if ($SampleApp) { $properties += '-p:SpokeSample=true' }", self.build_script)
        self.assertIn("if (-not $folderOnly) {\n        [IO.Compression.ZipFile]::CreateFromDirectory", self.build_script)
        for script in DESKTOP.parent.glob("*.ps1"):
            if script.name != "build.ps1":
                self.assertNotIn("SpokeSample=", script.read_text(encoding="utf-8"), script.name)

    def test_the_old_switch_opens_nothing(self):
        main = between(self.app, "private static void Main()", "using var mutex")
        self.assertIn(
            "#if !SPOKE_BENCHMARK && !SPOKE_SAMPLE\n"
            "        // Earlier versions opened fictional mail with this switch. "
            "This program has none, and connected mail must not open in its place.\n"
            '        if (Environment.GetCommandLineArgs().Contains("--sample"))\n'
            "        {\n            Environment.ExitCode = 2;\n            return;\n        }\n#endif\n",
            main,
        )
        self.assertEqual(self.app.count("--sample"), 1)
        self.assertNotIn("sample", self.run_script.lower())
        # The desktop test starts the package with it and expects that exit code and no storage.
        refusal = between(self.desktop_test, "Start-Spoke -Arguments '--sample'", "Start-Spoke\n")
        self.assertIn("$script:app.ExitCode -ne 2", refusal)
        self.assertIn("Test-Path -LiteralPath $storage", refusal)

    def test_sending_reads_the_same_everywhere(self):
        composer = (DESKTOP / "Composer.cs").read_text(encoding="utf-8")
        for source in (composer, self.desktop_test):
            self.assertNotIn("simulat", source.lower())
        self.assertNotIn("delivered to recipients", composer)
        self.assertIn("$script:ui.Disabled('Send')", self.desktop_test)

    def test_names_used_by_the_desktop_test_remain(self):
        self.assertIn("$script:ui.Shows($text, 'Spoke') -and $script:ui.FocusedEdit('Email address', '')", self.desktop_test)
        self.assertIn("$script:ui.Press('Continue')", self.desktop_test)
        self.assertIn("$script:ui.Press('Back')", self.desktop_test)
        self.assertIn('Theme.Text("Spoke")', self.welcome)
        self.assertIn('AutomationProperties.SetName(address, "Email address");', self.form)
        self.assertIn("AutomationProperties.SetName(button, label);", self.form)

    def test_lookup_needs_submit_and_does_not_start_sign_in(self):
        typing = between(self.form, "address.TextChanging +=", "async Task Continue()")
        lookup = between(self.form, "async Task Continue()", "void Back()")
        self.assertIn("lookup.Cancel();", typing)
        self.assertNotIn("AccountSetup.Find(", typing)
        self.assertIn("await AccountSetup.Find(", lookup)
        self.assertIn("!lookup.Active(request) || !Current()", lookup)
        self.assertIn("if (!route.ServersOnly) Providers(route);", lookup)
        self.assertIn("if (route.ServersOnly || route.ReviewServers) await Servers(route);", lookup)
        self.assertNotIn("SignIn(", lookup)
        self.assertIn("if (!e.KeyStatus.WasKeyDown) await Run(Continue);", self.form)

    def test_the_desktop_test_starts_the_sample_program_itself(self):
        script = self.desktop_test
        self.assertIn(
            "$program = if ($Sample) { Join-Path $SampleApp 'SpokeSample.exe' } else { Join-Path $work 'SpokeMail.exe' }", script
        )
        # Windows PowerShell 5.1 can bind -File parameters before it sets the script directory.
        self.assertNotIn("$PSScriptRoot", between(script, "param(", "$ErrorActionPreference"))
        self.assertIn("Join-Path $PSScriptRoot 'Desktop/bin/package/Spoke-win-x64-development.zip'", script)
        sample = between(script, "if ($Direct) {", "if ($ScreenshotFolder)").partition("} else {")[2]
        self.assertIn("$SampleApp = Join-Path $PSScriptRoot 'Desktop/bin/package/sample'", sample)
        self.assertIn("$app = Join-Path $output ($SampleApp ? 'sample' : 'local')", self.build_script)
        self.assertNotIn("Press('Try sample inbox')", script)
        self.assertNotIn("Shows($button, 'Try sample inbox')", script)
        self.assertGreaterEqual(script.count("Absent($button, 'Try sample inbox')"), 2)
        run = script.split("# ---- Run", 1)[1]
        first, later = run.split("Test-ServerReview", 1)
        self.assertIn("if ($Direct) { Start-Spoke -Shortcut $startLink } else { Start-Spoke }", first)
        self.assertIn("Test-FirstUse 'Decline and exit'\n    Start-Spoke\n    Test-FirstUse 'Accept'", first)
        self.assertNotIn("-Sample", first)
        # Reopen the empty profile once to verify the terms receipt before any sample mail.
        reopen = later.index("Start-Spoke\n    Wait-Until 'sign-in without a second terms review'")
        sample_start = later.index("Start-Spoke -Sample")
        self.assertLess(reopen, sample_start)
        self.assertIn("Stop-Spoke", later[reopen:sample_start])
        self.assertNotIn("Start-Spoke\n", later[sample_start:])
        # One sample launch must close immediately, before waiting for the
        # inbox. The following launch must still reach the stored sample.
        self.assertEqual(script.count("Start-Spoke -Sample\n"), 5)
        starts = later[sample_start:].split("Start-Spoke -Sample\n")[1:]
        self.assertEqual(len(starts), 3)
        self.assertTrue(starts[1].lstrip().startswith("Stop-Spoke\n"))
        self.assertTrue(starts[2].lstrip().startswith("Assert-SampleInbox $StartSeconds\n"))

    def test_work_can_be_seen_and_ends_after_an_error(self):
        option = between(self.form, "Button Option(", "void Providers(")
        run = option.index("if (cancel == null) await run();")
        self.assertLess(option.index("Busy(true);"), run)
        self.assertLess(run, option.index("finally"))
        self.assertLess(option.index("finally"), option.index("Busy(false);"))
        self.assertIn("if (Current() && button.IsLoaded && !HasFocus(stage)) Enter(button);", option)
        self.assertIn("if (sibling != button) sibling.IsEnabled = !busy;", option)

    def test_browser_and_server_sign_in_use_setup_errors(self):
        browser = between(self.workspace, "private async Task SignIn(", "private async Task Connected(")
        servers = (DESKTOP / "Servers.cs").read_text(encoding="utf-8")
        submit = between(servers, "async Task Submit(string secret,", "try { await ShowServerDialog(")
        for handler in (browser, submit):
            # Initial setup has no cached mailbox and does not retry sign-in automatically.
            self.assertIn(".SignInMessage, InfoBarSeverity.Error)", handler)
        self.assertIn('if (!dismissed) Say(note, problem.SignInMessage, InfoBarSeverity.Error)', submit)
        self.assertLess(submit.index("catch (MailException problem)"), submit.index("catch (Exception problem)"))
        self.assertIn("password.IsEnabled = separatePassword.IsEnabled = true;", submit)
        self.assertIn("password.Focus(FocusState.Programmatic);", submit)

    def test_download_details_precede_the_release_notes(self):
        updates = (DESKTOP / "Updates.cs").read_text(encoding="utf-8")
        offer = between(updates, "offerPanel.Children.Clear();", "status.Text = updateIssue")
        changes = offer.index("offer.Changes")
        for detail in ("Microsoft component terms", "Download ·", "Windows may show a publisher warning"):
            self.assertLess(offer.index(detail), changes)
        self.assertIn('blob/v{offer.Version}/notices/windows/ThirdPartyNotices.txt', offer)

    def test_direct_pair_is_verified_before_publication(self):
        direct = DESKTOP.parent / "installer/direct"
        pack = (direct / "pack.ps1").read_text(encoding="utf-8")
        verify = "& (Join-Path $PSScriptRoot 'verify.ps1') -Archive $Archive -Output $pair -SevenZip $SevenZip"
        self.assertIn(verify, pack)
        self.assertLess(pack.index(verify), pack.index("[IO.Directory]::Move($pair, $destination)"))
        self.assertIn("$work.Delete($true)", pack.split("finally", 1)[1])
        test = (direct / "test.ps1").read_text(encoding="utf-8")
        self.assertIn("SevenZip = $SevenZip", between(test, "$argsForBuild = @{", "Assert-Rejected"))

    def test_access_is_explained_when_signing_in(self):
        self.assertEqual(self.setup.count(ACCESS), 1)
        self.assertEqual(self.form.count("MailAccess"), 2)
        self.assertIn("var access = Theme.Text(MailAccess, Theme.Secondary);", self.form)
        self.assertIn("var waiting = Column(12, progress, access);", self.form)
        self.assertIn("(waiting.Visibility, waiting.VerticalAlignment) = (Visibility.Collapsed, VerticalAlignment.Top);", self.form)
        self.assertIn("waiting.Visibility = Shown(busy);", self.form)
        self.assertIn("if (browser) AutomationProperties.SetHelpText(button, MailAccess);", self.form)
        self.assertNotIn(ACCESS, self.settings)
        self.assertIn("AccountForm(Cancel)", self.connections)
        self.assertIn("AccountForm(intro: intro)", self.welcome)

    def test_every_mailbox_setting_keeps_its_route(self):
        for route in (
            "FindAddress(() => SignInAgain(account))",
            "AccessButton(account, pages)",
            "Remove(account)",
            "AddressReview(account, change)",
            "mail.DismissLostEdits(account.Id)",
            "outboxEdits.Retry(store, account.Id)",
            "await SaveSignature(account, box.Text",
            "ShowSnippets(account)",
            "await TrackingSetting(account)",
            "await AlertSetting(alerts, account)",
            "OpenTool(ShowRules, account)",
            "OpenTool(tool => Cleanup(tool), account)",
            "OpenTool(ShowAchievements, account)",
            "await WritingSettings(account, state.LocalAI)",
            "await OnDeviceSetting(account)",
            "await EndpointSetting(account)",
            "ChatGptSetting(account)",
        ):
            self.assertEqual(self.mailbox.count(route), 1, route)
        self.assertIn('add = Action("Add account", Do(Expand))', self.connections)
        self.assertIn('AccountForm(Cancel)', self.connections)
        self.assertIn('Enter(address);', self.connections)

    def test_signature_changes_reload_the_saved_search_buttons_for_the_same_account(self):
        save = between(self.settings, "private async Task SaveSignature(", "private async Task CloseSettings(")
        self.assertNotIn(".Accounts()", save)
        steps = [
            "Mailboxes.SameMailbox(a, account)",
            "await owner.SetSignature(account.Id, signature)",
            "if (owner != mail || closing) return",
            "Mailboxes.WithSignature(accounts, account, saved)",
            "accounts = updated",
            "await LoadSearches()",
            "await ShowSettings()",
        ]
        positions = [save.index(step) for step in steps]
        self.assertEqual(positions, sorted(positions))

    def test_pairing_is_a_device_setting_separate_from_adding_a_mailbox(self):
        settings = between(self.settings, "private async Task ShowSettings()", "FocusedSetting()")
        self.assertIn("WindowsWriter.Packaged || await owner.Pairing().Kept()", settings)
        devices = between(settings, "if (pairing)", 'Theme.Text("View"')
        self.assertIn('Theme.Text("Devices"', devices)
        self.assertIn('Action("Manage", "Manage paired phones", ShowPairing)', devices)
        self.assertNotIn("ShowPairing", self.connections)

    def test_automation_names_remain(self):
        for name in (
            '"Sign in to " + account.Email + " again"',
            '"Remove " + account.Email',
            '"Dismiss notice for " + account.Email',
            '"Retry failed changes in " + account.Email',
            '"Edit signature"',
            '"Edit snippets for " + account.Email',
            '"Manage auto-label rules for " + account.Email',
            '"Choose a sender in " + account.Email',
            '"View inbox achievements for " + account.Email',
            '"Manage paired phones"',
            '"Remove search " + row.Title, () => RemoveSavedSearch(row)',
            '"Third-party notices"',
            '"Reading pane beside the list"',
            '"Compact list"',
            '"Keyboard shortcuts below the list"',
        ):
            self.assertIn(name, self.settings)

    def test_folded_mailboxes_still_show_their_state(self):
        label = 'AutomationProperties.SetName(row, $"{account.Email}, {summary.Text}")'
        self.assertIn(label, self.mailbox.split("updates.Add(account.Id", 1)[0])
        self.assertRegex(self.mailbox, r"IsExpanded = change != null \|\|")
        self.assertIn("mailboxFolds[account.Id] = true", self.mailbox)
        self.assertIn("mailboxFolds[account.Id] = false", self.mailbox)
        # The connection supplies the address warning on both the first and later reads.
        pump = (DESKTOP.parent / "Binding/SyncPump.cs").read_text(encoding="utf-8")
        connection = between(pump, "public sealed class MailboxConnection(", "public DateTimeOffset? PausedUntil(")
        self.assertIn('if (reviewingAddress) return ("New address to review"', connection)
        self.assertIn("new SyncPump.MailboxConnection(pump, account, state, change != null)", self.mailbox)
        self.assertIn('Summary(state, status?.Note ?? "")', self.mailbox)
        # Recheck all open Settings rows even if a sync is still running or the clock moved back.
        tick = between(self.workspace, "timer.Tick +=", "_ = Run(Poll)")
        self.assertIn("if (!MailShown) refreshMailboxSettings?.Invoke(null);", tick)
        self.assertIn("if (id == null) { foreach (var update in updates.Values) update(); }", self.settings)
        update = between(self.mailbox, "updates.Add(account.Id", "row.Expanding")
        guard = "if (connection.Read(pump, accounts) is not { } next) return;"
        self.assertIn(guard, update)
        # The button can change independently of the summary, even with no history to show.
        refresh = between(update, guard, "var text = Summary(next.State, next.Note)")
        self.assertIn("var progress = RefreshStatus(account);", refresh)
        self.assertIn('var label = progress ?? "Refresh";', refresh)
        self.assertIn("if (refresh.Content as string != label)", refresh)
        self.assertIn("refresh.Content = label;", refresh)
        self.assertIn("refresh.IsEnabled = progress == null;", refresh)
        self.assertIn('AutomationProperties.SetName(refresh, "Refresh " + account.Email +', refresh)
        self.assertIn("refresh.AllowFocusWhenDisabled = true;", self.mailbox)
        # Snapshot equality alone cannot skip the current text or its accessible name.
        self.assertNotIn("return;", refresh)
        self.assertIn("var text = Summary(next.State, next.Note); if (summary.Text == text) return; "
                      "summary.Text = text; " + label, " ".join(update.split()))
        self.assertNotIn("IsExpanded", update)
        for state in ("notes.Add(note)", "changes waiting", "changes failed"):
            self.assertIn(state, self.mailbox)
        # The same progress text as the inbox takes precedence over the missing-mail fallback.
        self.assertIn("long now = Now;", self.mailbox)
        self.assertIn("if (snapshot.HistoryNote(now, CultureInfo.CurrentCulture, pump.PausedUntil(account.Id) != null, account.Kind) "
                      "is string progress) notes.Add(progress);", " ".join(self.mailbox.split()))
        self.assertIn('else if (snapshot.Incomplete) notes.Add("Some mail may be missing on this device");',
                      self.mailbox)

    def test_only_welcome_uses_its_own_theme_colors(self):
        self.assertIn('x:Key="WelcomePaper" Color="#080808"', self.frame)
        self.assertIn('x:Key="WelcomePaper" Color="#FFFFFF"', self.frame)
        contrast = between(self.frame, 'x:Key="HighContrast">', '</ResourceDictionary>')
        self.assertIn('SystemColorWindowColor', contrast)
        self.assertIn('SystemColorWindowTextColor', contrast)
        self.assertIn('x:Key="PreviewOpacity">0', contrast)
        self.assertIn('colors.ThemeDictionaries["HighContrast"] = new ResourceDictionary();', self.setup)
        colors = {item.get("{http://schemas.microsoft.com/winfx/2006/xaml}Key"): item.get("Color")
                  for item in ET.fromstring(self.button)}
        self.assertEqual(colors["AccentButtonBackground"], "#D23E20")
        self.assertEqual(colors["AccentButtonForeground"], "#FFFFFF")
        self.assertIn('next.Resources = WelcomeButton();', between(self.form, 'if (intro != null)', 'var connect ='))
        for source in (self.setup.replace(self.frame, "").replace(self.button, ""), self.settings):
            self.assertIsNone(re.search(r"SolidColorBrush|Colors\.|#[0-9A-Fa-f]{6}", source))


if __name__ == "__main__":
    unittest.main()
