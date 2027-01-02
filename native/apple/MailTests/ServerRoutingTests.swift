import XCTest
@testable import Spoke

/// Exercise the packaged Rust library without connecting or loading any account.
@MainActor
final class ServerRoutingTests: XCTestCase {
    private let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    private var engine: MailEngine!

    override func setUp() async throws {
        guard MailRun.testHost, !MailRun.usesCredentials else { throw MailFailure(code: "denied") }
        engine = try await MailEngine.open(directory: folder, key: Data(repeating: 35, count: 32).base64EncodedString())
    }

    override func tearDown() async throws {
        await engine?.shutdown()
        try? FileManager.default.removeItem(at: folder)
    }

    func testFirstConnectionStaysInPlaceWhileTheNewAccountLoads() {
        let workspace = Workspace()
        workspace.engine = engine
        workspace.signIn(.imap)
        XCTAssertEqual(workspace.sheet, .firstServer)
        XCTAssertNil(workspace.presentedSheet)
        let account = MailAccount(id: "desk", provider: .imap, email: "desk@example.test",
                                  name: "", aliases: [], signature: "", sample: false)
        workspace.accounts = [account]
        XCTAssertNil(workspace.presentedSheet)
        workspace.sheet = nil
        workspace.signIn(.pop3)
        XCTAssertEqual(workspace.presentedSheet, .servers)
        XCTAssertNil(workspace.serverAccount)
        workspace.sheet = nil
        workspace.signIn(.imap, existing: account)
        XCTAssertEqual(workspace.presentedSheet, .servers)
        XCTAssertEqual(workspace.serverAccount, account)
    }

    func testPasswordWarningReturnsToAccountsWithoutFilteringTheInbox() throws {
        let mail = Workspace()
        let accounts = ["work", "home"].map { id in
            MailAccount(id: id, provider: .imap, email: "\(id)@example.test",
                        name: "", aliases: [], signature: "", sample: false)
        }
        mail.engine = engine
        mail.accounts = accounts
        let target = accounts[1]
        mail.syncFailed(target, MailFailure(code: "unauthorized"))
        mail.openSyncSettings(try XCTUnwrap(mail.visibleSyncIssue))
        mail.signIn(.imap, existing: target)
        XCTAssertEqual(mail.presentedSheet, .servers)
        XCTAssertEqual(mail.serverAccount, target)
        // Only exercise the route, without making any provider requests.
        mail.engine = nil
        try mail.finishSignIn(target, existing: mail.serverAccount)
        XCTAssertEqual(mail.sheet, .accounts)
        XCTAssertEqual(mail.syncSettingsAccount, target.id)
        XCTAssertNil(mail.syncIssues[target.id])
        XCTAssertNil(mail.accountId)
    }

    func testAddressDeterminesAvailableSignInMethodsWithoutConnecting() async throws {
        let both = ConnectionRoutes { _ in true }
        let microsoftOnly = ConnectionRoutes { $0 == .graph }
        let manual = ConnectionRoutes { _ in false }
        XCTAssertEqual(both.supportedMail, "Gmail, Outlook, iCloud, IMAP or POP3")
        XCTAssertEqual(microsoftOnly.supportedMail, "Outlook, iCloud, IMAP or POP3")
        XCTAssertEqual(ConnectionRoutes { $0 == .gmail }.supportedMail, "Gmail, iCloud, IMAP or POP3")
        XCTAssertEqual(manual.supportedMail, "iCloud, IMAP or POP3")
        for (email, expected) in [
            ("  ada@GOOGLEMAIL.COM  ", ConnectionRoutes.Destination.signIn(.gmail)),
            ("ada@hotmail.com", .signIn(.graph)), ("ada@unit.onmicrosoft.com", .signIn(.graph)),
            ("ada@custom.example", .choose), ("ada@gmail.com.example", .choose),
            ("ada@icloud.com", .manual), ("ada@fastmail.com", .manual)
        ] {
            let info: MailSettingsResult = try await engine.call(.init(op: "mailSettings", email: email))
            XCTAssertEqual(both.destination(for: info), expected, email)
            if expected == .choose {
                XCTAssertEqual(manual.destination(for: info), .manual)
                XCTAssertEqual(microsoftOnly.destination(for: info), .choose)
            } else if expected == .signIn(.gmail) {
                guard case .unavailable = microsoftOnly.destination(for: info) else {
                    return XCTFail("An unconfigured OAuth provider fell back to password entry")
                }
            }
        }
        for address in ["ada@pm.me", "ada@tuta.io"] {
            let info: MailSettingsResult = try await engine.call(.init(op: "mailSettings", email: address))
            guard case .unavailable = both.destination(for: info) else { return XCTFail(address) }
        }
        let accounts: [MailAccount] = try await engine.call(.init(op: "accounts"))
        XCTAssertTrue(accounts.isEmpty)
    }

    func testSetupPointsToTheFieldToCorrect() {
        var form = MailServerSettings(provider: .imap, email: "ada@example.test", username: "",
                                      incomingHost: "", incomingPort: 0, smtpUsername: "",
                                      smtpHost: "smtp.example.test:587", smtpPort: 65536, startTls: true)
        XCTAssertEqual(form.firstProblem?.field, .host(incoming: true))
        form.incomingHost = "imap.example.test"
        XCTAssertEqual(form.firstProblem?.field, .port(incoming: true))
        form.incomingPort = 993
        XCTAssertEqual(form.firstProblem?.field, .user(incoming: true))
        form.username = "ada"
        XCTAssertEqual(form.firstProblem?.field, .host(incoming: false))
        form.smtpHost = "smtp.example.test"
        XCTAssertEqual(form.firstProblem?.field, .port(incoming: false))
        form.smtpPort = 465
        XCTAssertEqual(form.firstProblem?.field, .user(incoming: false))
        form.smtpUsername = form.email
        XCTAssertEqual(form.firstProblem?.field, .port(incoming: false))
        form.smtpPort = 587
        XCTAssertNil(form.firstProblem)
        for host in ["not a host", "smtp.GMAIL.com", "mail.office365.com", "google.com",
                     "smtp.example.test:465", "s.example..test", "127.0.0.1", "mail.-invalid.test"] {
            form.smtpHost = host
            XCTAssertEqual(form.firstProblem?.field, .host(incoming: false), host)
        }
        form.smtpHost = "smtp.notgoogle.com"
        XCTAssertNil(form.firstProblem)
    }

    func testProtocolSwitchUsesTheProviderHostAndKeepsSMTP() async throws {
        let offer: MailSettingsResult = try await engine.call(.init(op: "mailSettings", email: "ada@web.de"))
        var value = try XCTUnwrap(offer.settings)
        XCTAssertEqual(value.provider, .imap)
        XCTAssertEqual(value.incomingHost, "imap.web.de")
        XCTAssertFalse(value.incomingStartTls)
        XCTAssertTrue(value.startTls)
        let pop = try XCTUnwrap(value.pop3Draft(offer.pop3Settings))
        let imap = value.selectIncomingProtocol(.pop3, restoring: pop)
        XCTAssertEqual(value.incomingHost, "pop3.web.de")
        XCTAssertEqual(value.incomingPort, 995)
        XCTAssertEqual(value.smtpHost, "smtp.web.de")
        XCTAssertEqual(value.smtpPort, 587)
        XCTAssertNil(value.setupIssue)
        _ = value.selectIncomingProtocol(.imap, restoring: imap)
        XCTAssertEqual(value, offer.settings)
    }

    func testManualSetupNeedsBothServerNamesBeforeContinuing() async throws {
        let route: MailSettingsResult = try await engine.call(.init(op: "mailSettings", email: "ada@custom.example"))
        var settings = try XCTUnwrap(route.settings)
        XCTAssertFalse(settings.hasServerNames)
        settings.incomingHost = "imap.custom.example"
        settings.smtpHost = "\n   "
        XCTAssertFalse(settings.hasServerNames)
        settings.smtpHost = "smtp.custom.example"
        XCTAssertTrue(settings.hasServerNames)
        settings.incomingHost = ""
        XCTAssertFalse(settings.hasServerNames)
        settings.incomingHost = "https://imap.custom.example"
        XCTAssertTrue(settings.hasServerNames)
        XCTAssertEqual(settings.firstProblem?.field, .host(incoming: true))
    }

    func testUnknownDomainsAndProviderSignInNeverSuggestAPasswordDestination() async throws {
        let microsoft: MailSettingsResult = try await engine.call(.init(op: "mailSettings", email: "ada@Outlook.JP"))
        XCTAssertEqual(microsoft.provider, .graph)
        XCTAssertEqual(microsoft.restriction, "oauth")
        XCTAssertNil(microsoft.settings)
        XCTAssertNil(microsoft.pop3Settings)
        for email in ["ada@other.web.de", "ada@gmail.com", "ada@outlook.com"] {
            let route: MailSettingsResult = try await engine.call(.init(op: "mailSettings", email: email))
            XCTAssertNil(route.pop3Settings)
            XCTAssertTrue(route.settings?.incomingHost.isEmpty ?? true)
            XCTAssertTrue(route.settings?.smtpHost.isEmpty ?? true)
        }
        let cloud: MailSettingsResult = try await engine.call(.init(op: "mailSettings", email: "ada@icloud.com"))
        XCTAssertEqual(cloud.settings?.username, "ada")
        XCTAssertEqual(cloud.settings?.smtpUsername, "ada@icloud.com")
        var pasted = try XCTUnwrap(cloud.settings)
        XCTAssertTrue(pasted.usesICloudServers)
        pasted.incomingHost = "  imap.mail.me.com "
        pasted.smtpHost = "smtp.mail.me.com\n"
        XCTAssertEqual(pasted.trimmingServerNames, cloud.settings)
        pasted.smtpHost = "smtp.mail.me.com.example"
        XCTAssertFalse(pasted.trimmingServerNames.usesICloudServers)
        pasted.incomingHost = "imap. mail.me.com"
        XCTAssertEqual(pasted.trimmingServerNames.firstProblem?.field, .host(incoming: true))
        XCTAssertNil(cloud.pop3Settings)
    }
}

@MainActor
final class ServerEntryFieldTests: XCTestCase {
    func testReturnVisitsOnlyVisibleServerFieldsBeforeReview() {
        let incoming = ServerEntryField.host(incoming: true)
        let outgoing = ServerEntryField.host(incoming: false)
        XCTAssertEqual(incoming.nextServerField(advanced: false), outgoing)
        XCTAssertNil(outgoing.nextServerField(advanced: false))

        let fields: [ServerEntryField] = [
            incoming, .port(incoming: true), .user(incoming: true),
            outgoing, .port(incoming: false), .user(incoming: false)
        ]
        for (field, next) in zip(fields, fields.dropFirst()) {
            XCTAssertEqual(field.nextServerField(advanced: true), next)
        }
        XCTAssertNil(fields.last?.nextServerField(advanced: true))
    }
}

@MainActor
final class ServerSetupCredentialsTests: XCTestCase {
    func testReconnectPreselectsOnlyTheModeAndRequiresFreshPasswords() {
        for separate in [true, false] {
            var credentials = ServerSetupCredentials(separateSMTP: separate)
            XCTAssertEqual(credentials.separateSMTP, separate)
            XCTAssertEqual(credentials.password, "")
            XCTAssertEqual(credentials.outgoingPassword, "")
            XCTAssertFalse(credentials.ready)
            XCTAssertNil(credentials.take())
            credentials.password = "fresh password"
            XCTAssertEqual(credentials.ready, !separate)
            credentials.selectSeparateSMTP(!separate)
            XCTAssertFalse(credentials.ready)
            XCTAssertNil(credentials.take())
        }
    }

    func testPasswordDestinationsIdentifyBothHostsAndPorts() {
        var settings = MailServerSettings(
            provider: .imap, email: "ada@example.test", username: "ada", incomingHost: "mail.example.test", incomingPort: 993,
            smtpUsername: "ada", smtpHost: "smtp.example.test", smtpPort: 465, startTls: false)
        XCTAssertEqual(settings.passwordDestinations(separateSMTP: false),
                       "Spoke sends the same app password to mail.example.test:993 and smtp.example.test:465.")
        XCTAssertEqual(settings.passwordDestinations(separateSMTP: true),
                       "Spoke sends the IMAP password to mail.example.test:993 and the SMTP password to smtp.example.test:465.")
        settings.provider = .pop3
        settings.incomingPort = 995
        settings.smtpHost = settings.incomingHost
        XCTAssertEqual(settings.passwordDestinations(separateSMTP: true),
                       "Spoke sends the POP3 password to mail.example.test:995 and the SMTP password to mail.example.test:465.")
    }

    func testSharedPasswordIsTheDefaultAndIsNotTrimmed() throws {
        var credentials = ServerSetupCredentials()
        XCTAssertFalse(credentials.separateSMTP)
        XCTAssertFalse(credentials.ready)
        credentials.password = "  incoming secret  "
        // A hidden outgoing value must never override the explicitly shared mode.
        credentials.outgoingPassword = "unused secret"

        let attempt = try XCTUnwrap(credentials.take())
        XCTAssertEqual(attempt.password, "  incoming secret  ")
        XCTAssertNil(attempt.outgoingPassword)
        XCTAssertEqual(credentials.password, "")
        XCTAssertEqual(credentials.outgoingPassword, "")
        XCTAssertFalse(credentials.ready)
    }

    func testSeparateModeRequiresBothPasswordsAndPreservesTheirMapping() throws {
        var credentials = ServerSetupCredentials()
        credentials.selectSeparateSMTP(true)
        credentials.password = "incoming secret"
        XCTAssertFalse(credentials.ready)
        credentials.outgoingPassword = " \n\t "
        XCTAssertFalse(credentials.ready)
        credentials.outgoingPassword = "  outgoing secret  "
        credentials.password = " \n "
        XCTAssertFalse(credentials.ready)
        credentials.password = "incoming secret"
        XCTAssertTrue(credentials.ready)

        let attempt = try XCTUnwrap(credentials.take())
        XCTAssertEqual(attempt.password, "incoming secret")
        XCTAssertEqual(attempt.outgoingPassword, "  outgoing secret  ")
        XCTAssertEqual(credentials.password, "")
        XCTAssertEqual(credentials.outgoingPassword, "")
        XCTAssertTrue(credentials.separateSMTP)
        XCTAssertFalse(credentials.ready)
    }

    func testChangingPasswordModeRequiresFreshEntryInBothDirections() {
        var credentials = ServerSetupCredentials()
        credentials.password = "shared secret"
        credentials.selectSeparateSMTP(true)
        XCTAssertEqual(credentials.password, "")
        XCTAssertEqual(credentials.outgoingPassword, "")
        XCTAssertFalse(credentials.ready)

        credentials.password = "incoming secret"
        credentials.outgoingPassword = "outgoing secret"
        credentials.selectSeparateSMTP(false)
        XCTAssertEqual(credentials.password, "")
        XCTAssertEqual(credentials.outgoingPassword, "")
        XCTAssertFalse(credentials.ready)

        credentials.password = "new shared secret"
        credentials.selectSeparateSMTP(true)
        XCTAssertEqual(credentials.password, "")
        XCTAssertEqual(credentials.outgoingPassword, "")
        XCTAssertFalse(credentials.ready)
    }

    func testClearingKeepsSeparateModeAndInvalidAttemptsDiscardBothValues() {
        var credentials = ServerSetupCredentials()
        credentials.selectSeparateSMTP(true)
        credentials.password = "incoming secret"
        credentials.outgoingPassword = "outgoing secret"
        credentials.clear()
        XCTAssertTrue(credentials.separateSMTP)
        XCTAssertEqual(credentials.password, "")
        XCTAssertEqual(credentials.outgoingPassword, "")
        XCTAssertFalse(credentials.ready)

        credentials.password = "incoming secret"
        XCTAssertNil(credentials.take())
        XCTAssertEqual(credentials.password, "")
        XCTAssertEqual(credentials.outgoingPassword, "")
        XCTAssertTrue(credentials.separateSMTP)
        XCTAssertFalse(credentials.ready)
    }
}
