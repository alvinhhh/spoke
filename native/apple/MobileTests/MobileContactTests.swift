#if os(iOS)
import SwiftUI
import XCTest
@testable import Spoke

@MainActor
final class MobileContactTests: XCTestCase {
    private func columns(_ width: CGFloat, scale: CGFloat = 1, contact: Bool = true) -> TabletColumns {
        TabletColumns(width: width, sidebar: 232 * scale, contact: 288 * scale, wantsContact: contact)
    }

    func testSideColumnsNeverSqueezeTheReader() {
        for width in stride(from: CGFloat(780), through: 1500, by: 1) {
            for scale in [CGFloat(1), 1.35, 3] {
                for wanted in [true, false] {
                    let layout = columns(width, scale: scale, contact: wanted)
                    let sides = (layout.showsSidebar ? 232 * scale : 0) + (layout.contactFits && wanted ? 288 * scale : 0)
                    if sides > 0 { XCTAssertGreaterThanOrEqual(width - sides - layout.list, 440) }
                    XCTAssertGreaterThanOrEqual(layout.list, 318)
                    XCTAssertLessThanOrEqual(layout.list, 390)
                }
            }
        }
    }

    func testTabletSizesChooseTheirColumns() {
        for (width, sidebar, contact) in [(CGFloat(834), false, false), (1024, true, false),
                                          (1194, true, false), (1366, true, true)] {
            XCTAssertEqual(columns(width).showsSidebar, sidebar, "\(width)")
            XCTAssertEqual(columns(width).contactFits, contact, "\(width)")
        }
        XCTAssertFalse(columns(1366, scale: 3).showsSidebar)
        XCTAssertTrue(columns(1366, contact: false).contactFits, "A hidden column can be shown again.")
        XCTAssertGreaterThan(columns(1366, contact: false).list, columns(1366).list)
    }
}
#endif
