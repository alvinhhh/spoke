"""Source checks for the Windows setup page and Settings."""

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

    def test_configured_providers_are_primary_peers(self):
        self.assertIn(
            'if (google) connect.Children.Add(Option("Connect Google", () => SignIn(Provider.Gmail), primary: true));',
            self.welcome,
        )
        self.assertIn(
            'if (microsoft) connect.Children.Add(Option("Connect Microsoft", () => SignIn(Provider.Graph), primary: true));',
            self.welcome,
        )
        self.assertIn('Option("Connect by email address", ConnectOther, primary: !google && !microsoft', self.welcome)
        self.assertIn('Option("Try sample inbox", () => Open(true), quiet: true)', self.welcome)

    def test_names_used_by_the_desktop_test_remain(self):
        script = (DESKTOP.parent / "test-desktop.ps1").read_text(encoding="utf-8")
        for name in ("Connect a mailbox", "Connect by email address", "Try sample inbox"):
            self.assertIn(f"'{name}'", script)
            self.assertIn(f'"{name}"', self.welcome)
        self.assertIn("AutomationProperties.SetName(button, label);", self.welcome)

    def test_work_can_be_seen_and_ends_after_an_error(self):
        option = between(self.welcome, "Button Option(", "bool google")
        run = option.index("try { await run(); }")
        self.assertLess(option.index("Busy(1);"), run)
        self.assertLess(run, option.index("finally"))
        self.assertLess(option.index("finally"), option.index("Busy(-1);"))
        self.assertIn("if (button.IsLoaded && !HasFocus(stage)) Enter(button);", option)
        self.assertNotIn("IsEnabled", option)

    def test_access_is_explained_once_on_each_page(self):
        self.assertEqual(self.setup.count(ACCESS), 1)
        self.assertEqual(self.welcome.count("MailAccess"), 1)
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
        for route in ("ShowPairing", "Open(false)", "SignIn(Provider.Gmail)", "SignIn(Provider.Graph)", "ConnectOther", "Open(true)"):
            self.assertIn(route, self.connections)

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
            '"Leave the sample inbox"',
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
