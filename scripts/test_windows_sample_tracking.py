"""Source checks for the Windows sample tracking controls."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1] / "native/windows"


class WindowsSampleTrackingTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.settings = (ROOT / "Desktop/Tracking.cs").read_text()
        cls.tracking = (ROOT / "Binding/Tracking.cs").read_text()
        cls.activity = (ROOT / "Desktop/OpenActivity.cs").read_text()
        cls.rows = (ROOT / "Binding/OpenActivity.cs").read_text()

    def test_sample_routes_before_the_service_form(self):
        form = self.settings.split("private async Task ShowTracking(", 1)[1]
        branch = form.split("bool history", 1)[0]
        self.assertIn("if (tool.Account.Sample)", branch)
        self.assertIn("await ShowSampleTracking(tool, client, saved);", branch)
        self.assertIn("return;", branch)
        self.assertIn('Input("Image service address (optional)")', form)
        self.assertIn("ConfirmService(tool, client, saved, next)", form)

    def test_sample_form_only_configures_the_local_choice(self):
        form = self.settings.split("private async Task ShowSampleTracking(", 1)[1].split(
            "private async Task<bool> ConfirmService(", 1
        )[0]
        self.assertIn('Content = "Show sample opens", IsChecked = saved.Pixel', form)
        self.assertIn('Content = "Ask for a read receipt", IsChecked = saved.Receipt', form)
        self.assertIn("saved.SampleOpens(opens.IsChecked == true)", form)
        self.assertIn("Receipt = receipt.IsChecked == true", form)
        self.assertIn("confirmed: true", form)
        self.assertIn("ResetOpenActivity();", form)
        self.assertIn("RefreshOpenActivityScope();", form)
        self.assertIn("open.Session.Tracking.Reload()", form)
        for forbidden in ("Input(", "ConfirmService(", ".Events(", ".Check(", ".Revoke(", "https://"):
            self.assertNotIn(forbidden, form)

    def test_sample_origin_is_gated_and_receipt_is_preserved(self):
        choice = self.tracking.split("public TrackingSettings SampleOpens(", 1)[1].split(
            "// The settings as entered.", 1
        )[0]
        self.assertIn('if (!Sample) throw new MailException("denied");', choice)
        self.assertIn('return this with { Origin = "https://images.example.org", Pixel = enabled };', choice)
        self.assertNotIn("Receipt =", choice)
        self.assertIn('if (account.Sample) throw new MailException("imageSample");', self.tracking)

    def test_sample_drafts_have_local_wording(self):
        self.assertIn('now?.Sample == true ? "Show sample opens" : "Add a tracked image"', self.settings)
        self.assertIn('now is { Pixel: true, Sample: true } ? "Sample activity stays on this device."', self.settings)
        self.assertIn('Origin: null, Sample: true } ? "Turn on Show sample opens in Settings."', self.settings)
        self.assertIn('if (asks is { Pixel: true, Sample: true }) yield return "Shows sample opens";', self.settings)

    def test_unknown_recipients_and_both_load_times(self):
        self.assertIn('RecipientCount == 0 ? "Sent message"', self.rows)
        self.assertIn("row.RecipientCount < 0", self.rows)
        self.assertIn('RecipientCount == 1 && ImageEvent.PlainAddress(Recipient) is string address', self.rows)
        self.assertIn('? "To " + address', self.rows)
        self.assertNotIn('"To " + Recipient', self.rows)
        self.assertIn('content.Children.Add(ActivityText("First image load " + When(row.FirstLoadAt)))', self.activity)
        self.assertIn('"Latest image load " + time(LastLoadAt)', self.rows)
        self.assertIn('LatestClient is string client', self.rows)
        self.assertIn('content.Children.Add(ActivityText(row.LatestLoad(When)))', self.activity)
        self.assertIn('details.Children.Add(ActivityText("First image load " + When(row.FirstLoadAt)))', self.activity)
        self.assertIn('details.Children.Add(ActivityText(row.LatestLoad(When)))', self.activity)
        name = self.activity.split("Name(button,", 1)[1].split("ToolTipService", 1)[0]
        self.assertIn('First image load " + When(row.FirstLoadAt)', name)
        self.assertIn("row.LatestLoad(When)", name)
        self.assertIn("Sample activity", name)
        self.assertIn("don’t prove a message was read", self.activity)


if __name__ == "__main__":
    unittest.main()
