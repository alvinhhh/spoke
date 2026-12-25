import SwiftUI

struct ReminderAlertSetting: View {
    let alerts: ReminderAlerts
    let account: MailAccount
    @Environment(\.openURL) private var openURL

    #if os(macOS)
    private static let activated = NSApplication.didBecomeActiveNotification
    private static let limits = "Alerts appear while Spoke is open and your Mac is awake. They don’t name the sender or subject."
    private static let settings = "x-apple.systempreferences:com.apple.Notifications-Settings.extension"
    #else
    private static let activated = UIApplication.didBecomeActiveNotification
    private static let limits = "Alerts can be late because iOS decides when Spoke checks in the background. They don’t name the sender or subject."
    private static let settings = UIApplication.openNotificationSettingsURLString
    #endif

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Toggle("Follow-up alerts", isOn: Binding(
                get: { alerts.isOn(account.id) },
                set: { alerts.set($0, for: account.id) }
            )).disabled(!alerts.loaded)
            Text(Self.limits).font(.callout).foregroundStyle(MailColor.secondary)
            if alerts.couldNotSave(account.id) {
                Text("Couldn’t save this setting. Try again.").font(.callout).foregroundStyle(.red)
            }
        }
        .task(id: account.id) { await alerts.refreshPermission() }
        .onReceive(NotificationCenter.default.publisher(for: Self.activated)) { _ in
            Task { await alerts.refreshPermission() }
        }
        if let permission = alerts.blocked(account.id) {
            Text(permission == .undecided && alerts.isOn(account.id)
                ? "Spoke needs permission to show alerts. Turn this off and on again. Due follow-ups still appear in Spoke."
                : "Notifications are off for Spoke. Due follow-ups still appear in Spoke.")
                .foregroundStyle(.orange)
            Button("Open notification settings") { URL(string: Self.settings).map { openURL($0) } }
        }
    }
}
