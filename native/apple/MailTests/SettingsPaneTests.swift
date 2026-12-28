#if os(macOS)
import AppKit
import SwiftUI
import XCTest
@testable import Spoke

@MainActor
final class SettingsPaneTests: XCTestCase {
    private let now = Date(timeIntervalSince1970: 1_000)

    private func account(_ id: String) -> MailAccount {
        MailAccount(id: id, provider: .gmail, email: "\(id)@example.test", name: "", aliases: [], signature: "", sample: false)
    }

    private func offer(for id: String, expiresAt: Int64 = 2_000) -> AddressChange {
        AddressChange(accountId: id, previousAddress: "\(id)@example.test", newAddress: "new@example.test",
                      challenge: "challenge", expiresAt: expiresAt)
    }

    func testSettingsOpenOnGeneralForTheCurrentAccount() {
        let accounts = [account("one"), account("two")]
        let opening = SettingsPage.opening(accounts, offers: [:], preferred: "two", now: now)
        XCTAssertEqual(opening.page, .general)
        XCTAssertEqual(opening.account, "two")
        XCTAssertNil(SettingsPage.opening([], offers: [:], preferred: "two", now: now).account)
    }

    func testAccountMenuAndPaletteOpenTheSamePage() {
        let mail = Workspace()
        mail.accounts = [account("one"), account("two")]
        XCTAssertTrue(MailCommand.accounts.matches(["add", "account"], in: mail))
        MailCommand.accounts.run(in: mail)
        XCTAssertEqual(mail.sheet, .accounts)
        XCTAssertEqual(mail.sheet?.isSettings, true)
        let target = SettingsPage.opening(mail.accounts, offers: [:], preferred: "two", showAccounts: true)
        XCTAssertEqual(target.page, .accounts)
        XCTAssertEqual(target.account, "two")
        let changed = SettingsPage.opening(mail.accounts, offers: ["one": offer(for: "one")],
                                           preferred: "two", showAccounts: true, now: now)
        XCTAssertEqual(changed.account, "one")
        MailCommand.settings.run(in: mail)
        XCTAssertEqual(mail.sheet, .options)
    }

    func testAnAddressToReviewOpensItsAccountUntilItExpires() {
        let accounts = [account("one"), account("two")]
        let current = SettingsPage.opening(accounts, offers: ["two": offer(for: "two")], preferred: "one", now: now)
        XCTAssertEqual(current.page, .accounts)
        XCTAssertEqual(current.account, "two")
        let expired = SettingsPage.opening(accounts, offers: ["two": offer(for: "two", expiresAt: 999)], preferred: "one", now: now)
        XCTAssertEqual(expired.page, .general)
        XCTAssertEqual(expired.account, "one")
    }

    func testARemovedAccountGivesWayToOneThatRemains() {
        XCTAssertEqual(SettingsPage.account("two", in: [account("one"), account("two")])?.id, "two")
        XCTAssertEqual(SettingsPage.account("two", in: [account("one")])?.id, "one")
        XCTAssertNil(SettingsPage.account("two", in: []))
    }

    func testArrowKeysVisitEveryPageAndStopAtTheEnds() {
        var page = SettingsPage.general
        var visited = [page]
        while page.moved(by: 1) != page {
            page = page.moved(by: 1)
            visited.append(page)
        }
        XCTAssertEqual(visited, SettingsPage.allCases)
        XCTAssertEqual(SettingsPage.general.moved(by: -1), .general)
    }

    func testOnlyAccountPagesNameAnAccountAndEveryPageHasASymbol() {
        XCTAssertEqual(SettingsPage.allCases.filter(\.needsAccount), [.mail, .ai, .delivery])
        for page in SettingsPage.allCases {
            XCTAssertNotNil(NSImage(systemSymbolName: page.symbol, accessibilityDescription: nil), page.symbol)
        }
    }

    func testSettingsFitTheSmallestWindow() {
        let mail = Workspace()
        mail.accounts = [account("one"), account("a.much.longer.address.that.keeps.going.and.going")]
        let window = NSSize(width: 916, height: 570)
        let size = NSHostingController(rootView: SettingsPane().environment(mail)).sizeThatFits(in: window)
        XCTAssertLessThanOrEqual(size.width, window.width)
        XCTAssertLessThanOrEqual(size.height, window.height)
    }
}
#endif
