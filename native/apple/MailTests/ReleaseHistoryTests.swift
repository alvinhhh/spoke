import XCTest
@testable import Spoke

@MainActor
final class ReleaseHistoryTests: XCTestCase {
    func testHistoryShipsWithTheAppAndOmitsUnpublishedNotes() async throws {
        let entries = ReleaseHistory.bundled()
        XCTAssertEqual(entries.count, Set(entries.map(\.version)).count)
        let original = try XCTUnwrap(entries.first { $0.version == "1.0.2" })
        XCTAssertEqual(original.date, "2026-12-30")
        for entry in entries {
            XCTAssertEqual(entry.version.split(separator: ".").compactMap { UInt16($0) }.count, 3)
            XCTAssertFalse(entry.changes.isEmpty)
            XCTAssertTrue(entry.changes.allSatisfy { !$0.isEmpty })
        }
        for (latest, prior) in zip(entries, entries.dropFirst()) {
            XCTAssertGreaterThanOrEqual(latest.date, prior.date)
        }
    }

    #if os(macOS)
    func testGeneralSettingsFindUpdatesWithoutAnAccount() async {
        for phrase in ["automatic updates", "What’s new", "what's new", "whats new", "changelog", "release notes"] {
            XCTAssertTrue(SettingsSearch(phrase, hasAccount: false).pages.contains(.general), phrase)
        }
    }

    func testTestHostDoesNotCheckForUpdates() async {
        XCTAssertFalse(MacUpdates.supported)
        MacUpdates.shared.start()
        XCTAssertNil(MacUpdates.shared.available)
        XCTAssertFalse(MacUpdates.shared.ready)
    }
    #endif
}
