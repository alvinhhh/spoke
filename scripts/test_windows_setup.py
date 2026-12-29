"""Source checks for the Windows sign-in page, Settings and the sample test program."""

import hashlib
import re
import unittest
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

    def test_configured_providers_are_outlined_peers(self):
        self.assertIn(
            'if (google) connect.Children.Add(Option("Sign in with Google", "G", Art("GoogleSignIn.png", 20), '
            "() => SignIn(Provider.Gmail)));",
            self.welcome,
        )
        self.assertIn(
            'if (microsoft) connect.Children.Add(Option("Sign in with Microsoft", "M", Art("Microsoft.svg", 20), '
            "() => SignIn(Provider.Graph)));",
            self.welcome,
        )
        self.assertIn(
            'Option(google || microsoft ? "Other email account" : "Add email account", "I", envelope, ConnectOther, form: true)', self.welcome
        )
        self.assertEqual(self.welcome.count("Option("), 4)
        option = between(self.welcome, "Button Option(", "bool google")
        self.assertIn("button.Resources = Theme.Outline();", option)
        self.assertIn("button.MinHeight = 46;", option)
        self.assertIn("button.AccessKey = key;", option)
        # Every theme has its own outline. High Contrast keeps the system button.
        outline = between(self.theme, "private const string OutlineXaml", '""";')
        for theme in ('x:Key="Light"', 'x:Key="Dark"', '<ResourceDictionary x:Key="HighContrast" />'):
            self.assertIn(theme, outline)
        for state in ("ButtonBorderBrush", "ButtonBorderBrushPointerOver", "ButtonBackgroundPointerOver"):
            self.assertEqual(outline.count(f'x:Key="{state}"'), 2, state)

    def test_the_illustration_yields_space_to_sign_in(self):
        self.assertIn('Theme.Text("Spoke", Theme.Heading)', self.welcome)
        self.assertRegex(self.welcome, r"choices = Column\(\d+, name, connect\)")
        self.assertRegex(self.welcome, r"form = Column\(\d+, choices, waiting\)")
        self.assertRegex(self.welcome, r"page = Column\(\d+, letter, form\)")
        self.assertIn('StartPage("Sign in", page,', self.welcome)
        self.assertIn("form.Width = Math.Min(SignInWidth * scale, width)", self.welcome)
        self.assertIn("letter.Visibility = Shown(shown)", self.welcome)
        self.assertIn("side ? Orientation.Horizontal : Orientation.Vertical", self.welcome)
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
            self.assertIn(f'Art("{name}", 20)', self.welcome)
        self.assertIn('GetManifestResourceStream("Spoke." + file)', self.setup)

    def test_sign_in_art_is_embedded_with_the_name_used_by_the_page(self):
        art = DESKTOP.parent / "Resources" / "WelcomeLetter.png"
        with art.open("rb") as image:
            self.assertEqual(image.read(8), b"\x89PNG\r\n\x1a\n")
        self.assertIn('<EmbeddedResource Include="../Resources/WelcomeLetter.png" '
                      'LogicalName="Spoke.WelcomeLetter.png" />', self.project)
        self.assertIn('Art("WelcomeLetter.png", LetterWidth)', self.welcome)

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
        self.assertIn("$script:ui.Shows($text, 'Spoke') -and $script:ui.Shows($button, 'Add email account')", self.desktop_test)
        self.assertIn("$script:ui.Press('Add email account')", self.desktop_test)
        self.assertIn('Theme.Text("Spoke", Theme.Heading)', self.welcome)
        self.assertIn('var other = Option(', self.welcome)
        self.assertIn("AutomationProperties.SetName(button, label);", self.welcome)

    def test_the_desktop_test_starts_the_sample_program_itself(self):
        script = self.desktop_test
        self.assertIn(
            "$program = if ($Sample) { Join-Path $SampleApp 'SpokeSample.exe' } else { Join-Path $work 'SpokeMail.exe' }", script
        )
        self.assertIn("[string] $SampleApp = (Join-Path $PSScriptRoot 'Desktop/bin/package/sample')", script)
        self.assertIn("$app = Join-Path $output ($SampleApp ? 'sample' : 'local')", self.build_script)
        self.assertNotIn("Press('Try sample inbox')", script)
        self.assertNotIn("Shows($button, 'Try sample inbox')", script)
        self.assertGreaterEqual(script.count("Absent($button, 'Try sample inbox')"), 2)
        run = script.split("# ---- Run", 1)[1]
        first, later = run.split("Test-ServerReview", 1)
        self.assertIn("    Start-Spoke\n", first)
        self.assertNotIn("-Sample", first)
        self.assertLess(later.index("Stop-Spoke"), later.index("Start-Spoke -Sample"))
        # Every other start continues in the fictional store.
        self.assertEqual(script.count("Start-Spoke\n"), 1)
        self.assertEqual(script.count("Start-Spoke -Sample\n"), 4)

    def test_work_can_be_seen_and_ends_after_an_error(self):
        option = between(self.welcome, "Button Option(", "bool google")
        run = option.index("try { await run(); }")
        self.assertLess(option.index("Busy(1);"), run)
        self.assertLess(run, option.index("finally"))
        self.assertLess(option.index("finally"), option.index("Busy(-1);"))
        self.assertIn("if (button.IsLoaded && !HasFocus(stage)) Enter(button);", option)
        self.assertNotIn("IsEnabled", option)

    def test_access_is_explained_when_signing_in(self):
        self.assertEqual(self.setup.count(ACCESS), 1)
        # In view only while a provider's browser is open, and on those two buttons for a screen reader.
        self.assertEqual(self.welcome.count("MailAccess"), 2)
        self.assertIn("var access = Theme.Text(MailAccess, Theme.Secondary);", self.welcome)
        self.assertIn("var waiting = Column(12, progress, access);", self.welcome)
        self.assertIn("(waiting.Visibility, waiting.VerticalAlignment) = (Visibility.Collapsed, VerticalAlignment.Top);", self.welcome)
        self.assertIn("waiting.Visibility = Shown(working > 0);", self.welcome)
        providers = between(self.welcome, "if (google)", 'var other = Option(')
        self.assertIn("foreach (var provider in connect.Children) AutomationProperties.SetHelpText(provider, MailAccess);", providers)
        self.assertNotIn(ACCESS, self.settings)
        self.assertEqual(self.settings.count("MailAccess"), 1)
        self.assertIn("MailAccess", self.connections)

    def test_every_mailbox_setting_keeps_its_route(self):
        for route in (
            "FindAddress(() => SignInAgain(account))",
            "AccessButton(account, pages)",
            "Remove(account)",
            "AddressReview(account, change)",
            "mail.DismissLostEdits(account.Id)",
            "mail.Retry(account.Id)",
            "mail.SetSignature(account.Id",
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
        for route in ("SignIn(Provider.Gmail)", "SignIn(Provider.Graph)", "ConnectOther"):
            self.assertIn(route, self.connections)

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
            '"Remove search " + label',
            '"Third-party notices"',
            '"Reading pane beside the list"',
            '"Compact list"',
            '"Keyboard shortcuts below the list"',
        ):
            self.assertIn(name, self.settings)

    def test_folded_mailboxes_still_show_their_state(self):
        self.assertIn('AutomationProperties.SetName(row, $"{account.Email}, {summary.Text}")', self.mailbox)
        self.assertRegex(self.mailbox, r"IsExpanded = change != null \|\|")
        self.assertIn("mailboxFolds[account.Id] = true", self.mailbox)
        self.assertIn("mailboxFolds[account.Id] = false", self.mailbox)
        for state in ("New address to review", "changes waiting", "changes failed", "older mail is still loading"):
            self.assertIn(state, self.mailbox)

    def test_pages_use_theme_colors_only(self):
        for source in (self.setup, self.settings):
            self.assertIsNone(re.search(r"SolidColorBrush|Colors\.|#[0-9A-Fa-f]{6}", source))


if __name__ == "__main__":
    unittest.main()
