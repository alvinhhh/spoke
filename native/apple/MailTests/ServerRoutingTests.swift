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

    func testUnknownDomainsAndProviderSignInNeverSuggestAPasswordDestination() async throws {
        for email in ["ada@other.web.de", "ada@gmail.com", "ada@outlook.com"] {
            let route: MailSettingsResult = try await engine.call(.init(op: "mailSettings", email: email))
            XCTAssertNil(route.pop3Settings)
            XCTAssertTrue(route.settings?.incomingHost.isEmpty ?? true)
            XCTAssertTrue(route.settings?.smtpHost.isEmpty ?? true)
        }
        let cloud: MailSettingsResult = try await engine.call(.init(op: "mailSettings", email: "ada@icloud.com"))
        XCTAssertEqual(cloud.settings?.username, "ada")
        XCTAssertEqual(cloud.settings?.smtpUsername, "ada@icloud.com")
        XCTAssertNil(cloud.pop3Settings)
    }
}
