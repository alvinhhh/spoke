import AppKit
import WebKit
import XCTest
@testable import Spoke

final class FormattedMailTests: XCTestCase {
    private let receipt = #"""
    <h2>Paper Shop</h2>
    <table><tr><td>
      <table><caption>Receipt 104</caption>
        <thead><tr><th>Item</th><th style="text-align:right">Amount</th></tr></thead>
        <tbody><tr><td>Handbound notebook with a long reference ABCDEFGHIJKLMN0123456789</td>
          <td style="text-align:right">$14.50</td></tr></tbody>
      </table>
    </td></tr></table>
    <p style="font-size:14px;color:#304979">Pickup instructions</p>
    <ul><li>Bring the receipt and ask for the stationery counter on the second floor.</li></ul>
    <img src="spoke-image://local/3" alt="Notebook" width="120" height="60">
    """#

    @MainActor
    private final class Page {
        let controller = LetterController()
        let view: LetterWebView
        let window: NSWindow
        var height: CGFloat = 0
        var failures = 0

        init(_ fragment: String, links: Set<Int> = []) {
            view = controller.makeView(fragment: fragment, links: links)
            window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 285, height: 32),
                              styleMask: .borderless, backing: .buffered, defer: false)
            window.contentView = view
            controller.onHeight = { [weak self] in self?.height = $0 }
            controller.onFailure = { [weak self] in self?.failures += 1 }
            controller.update(pictures: [], dark: false, pointSize: 16)
        }

        func close() {
            controller.stop()
            window.contentView = nil
        }

        func check(_ body: String) async throws -> Bool {
            try await view.callAsyncJavaScript(body, contentWorld: .defaultClient) as? Bool == true
        }

        func assertReceiptLink(_ phase: String, _ body: String, file: StaticString = #filePath,
                               line: UInt = #line) async throws {
            // Capture measurements in the same turn as the checks, even for a pending image.
            let result = try await view.callAsyncJavaScript("""
                const main = document.querySelector('main');
                const link = main.querySelector('[role=link]');
                const picture = link?.querySelector('.picture');
                const label = picture?.querySelector(':scope > span');
                if (!label) return 'Missing linked picture or caption';
                const errors = [];
                function check(ok, field, value) {
                    if (!ok) errors.push(field + '=' + JSON.stringify(value));
                }
                function checkCaption(expected) {
                    const caption = label.getBoundingClientRect();
                    // WebKit can include surrounding line breaks for a block inside a link.
                    check(label.textContent === expected && link.innerText.trim() === expected,
                          'caption text', {expected, label:label.textContent, link:link.innerText});
                    check(picture.offsetWidth > innerWidth * .85, 'picture width', picture.offsetWidth);
                    check(caption.width > innerWidth * .85 && caption.height > 0,
                          'caption size', [caption.width, caption.height]);
                    check(main.scrollWidth <= main.clientWidth, 'scroll/client width', [main.scrollWidth, main.clientWidth]);
                    check(link.tabIndex === 0, 'link tabIndex', link.tabIndex);
                }
                \(body)
                return errors.length ? 'viewport=' + innerWidth + ' ' + errors.join(', ') : '';
                """, contentWorld: .defaultClient)
            XCTAssertEqual(result as? String, "", phase, file: file, line: line)
        }

        func wait(_ ready: () async throws -> Bool) async throws {
            let deadline = ContinuousClock.now + .seconds(12)
            while try await !ready() {
                guard ContinuousClock.now < deadline else { throw URLError(.timedOut) }
                try await Task.sleep(for: .milliseconds(25))
            }
        }

        func loaded() async throws {
            try await wait { height > 0 || failures > 0 }
            XCTAssertEqual(failures, 0)
            XCTAssertGreaterThan(height, 0)
        }
    }

    @MainActor
    func testNestedReceiptReflowsAndRespondsToAppearanceAndType() async throws {
        let page = Page(receipt)
        defer { page.close() }
        try await page.loaded()
        let narrow = page.height
        let intact = try await page.check("""
            const main = document.querySelector('main');
            return main.scrollWidth <= main.clientWidth && main.querySelectorAll('table').length === 2
                && main.innerText.includes('$14.50') && main.querySelector('caption').innerText === 'Receipt 104'
                && getComputedStyle(main.querySelector('tbody td[style]')).textAlign === 'right'
                && getComputedStyle(document.body).color === 'rgb(32, 33, 37)';
            """)
        XCTAssertTrue(intact)
        page.window.setContentSize(NSSize(width: 720, height: narrow))
        try await page.wait { page.height < narrow }
        let wide = page.height
        page.controller.update(pictures: [], dark: true, pointSize: 24)
        try await page.wait { page.height > wide }
        let dark = try await page.check("""
            return document.documentElement.classList.contains('dark')
                && getComputedStyle(document.body).color === 'rgb(244, 244, 245)'
                && getComputedStyle(document.body).fontSize === '24px'
                && document.documentElement.scrollWidth <= innerWidth;
            """)
        XCTAssertTrue(dark)
        XCTAssertEqual(page.failures, 0)
    }

    @MainActor
    private func picture(_ width: Int, height: Int = 20, index: Int = 3) throws -> ReaderPicture {
        let bitmap = try XCTUnwrap(CGContext(data: nil, width: width, height: height, bitsPerComponent: 8,
            bytesPerRow: width * 4, space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)?.makeImage())
        return ReaderPicture(index: index, item: .init(offset: 0, alt: "Notebook", remote: true),
                             bitmap: bitmap, backdrop: nil)
    }

    @MainActor
    func testReceiptLineBreaksResumeAfterAWrappingLabel() async throws {
        let page = Page("""
            <div style="white-space:pre-line;">Items
            <span style="white-space:normal;">Sage
            Notebook</span>
            Total
            $48</div>
            """)
        defer { page.close() }
        try await page.loaded()
        let lines = try await page.check(#"""
            const receipt = document.querySelector('main div');
            return receipt.innerText === 'Items\nSage Notebook\nTotal\n$48';
            """#)
        XCTAssertTrue(lines, "Only the product name wraps as ordinary prose")
    }

    @MainActor
    func testStackedReceiptArtworkDoesNotAcquireABlankRowBetweenPictures() async throws {
        let page = Page("""
            <a data-spoke-link="0"><img src="spoke-image://local/0" alt="Header" width="600"></a><br>\
            <a data-spoke-link="1"><img src="spoke-image://local/1" alt="Details" width="600"></a>
            """, links: [0, 1])
        defer { page.close() }
        try await page.loaded()
        let pictures = try [picture(600, height: 180, index: 0), picture(600, height: 120, index: 1)]
        page.controller.update(pictures: pictures, dark: true, pointSize: 20)
        try await page.wait { try await page.check("""
            return document.querySelectorAll('main img').length === 2 &&
                Array.from(document.querySelectorAll('main img')).every(i => i.naturalWidth > 0);
            """) }
        let adjoining = try await page.check("""
            const [top, bottom] = [...document.querySelectorAll('main [role=link] img')];
            return top && bottom &&
                Math.abs(top.getBoundingClientRect().bottom - bottom.getBoundingClientRect().top) <= 1;
            """)
        XCTAssertTrue(adjoining, "Two linked parts of one graphic should meet")
    }

    @MainActor
    func testReceiptBannersAndColumnsFitBeforeAndAfterLoadingAndResizing() async throws {
        let page = Page("""
            <table><tr><td style="padding:12px">
              <table><tr><td><img src="spoke-image://local/0" alt="Paper Shop" width="600" height="200"></td></tr></table>
              <table>
                <tr><td colspan="3"><img src="spoke-image://local/1" width="100%"></td></tr>
                <tr><td><code>\(String(repeating: "PS104ABC", count: 12))</code></td>
                  <td>24</td><td style="text-align:right"><strong>$1,024.00</strong></td></tr>
              </table>
              <table><tr><td><img src="spoke-image://local/2" width="300" height="300" alt="Notebook"></td>
                <td><p>Handbound notebook with refill pages</p>
                    <span>https://example.invalid/\(String(repeating: "catalog", count: 12))</span></td></tr></table>
              <table><tr><td>Journal</td><td>24</td><td>$1,024.00</td><td>$2,048.00</td></tr></table>
            </td></tr></table>
            """)
        defer { page.close() }
        try await page.loaded()
        let pictures = try [picture(1200, height: 400, index: 0), picture(1200, height: 300, index: 1),
                            picture(300, height: 300, index: 2)]
        for loaded in [false, true] {
            if loaded {
                page.controller.update(pictures: pictures, dark: false, pointSize: 16)
                try await page.wait {
                    try await page.check("""
                        return document.images.length === 3 && [...document.images].every(i => !i.hidden && i.naturalWidth);
                        """)
                }
            }
            for width in [285, 348, 500, 648, 285] {
                page.window.setContentSize(NSSize(width: width, height: 64))
                try await page.wait {
                    try await page.check("""
                        const main = document.querySelector('main');
                        return innerWidth === \(width) &&
                            Math.ceil(Math.max(main.scrollHeight, main.getBoundingClientRect().height)) === \(page.height);
                        """)
                }
                let context = "width \(width), loaded \(loaded)"
                let fits = try await page.check("""
                    const main = document.querySelector('main');
                    const range = document.createRange();
                    range.selectNodeContents(main);
                    return main.scrollWidth <= main.clientWidth &&
                        [...range.getClientRects()].every(r => r.left >= -1 && r.right <= innerWidth + 1);
                    """)
                XCTAssertTrue(fits, context)
                let columns = try await page.check("""
                    const lines = selector => {
                      const range = document.createRange();
                      range.selectNodeContents(document.querySelector(selector));
                      return range.getClientRects().length;
                    };
                    return lines('strong') === 1 && lines('code') > 1 && lines('p+span') > 1
                        && document.querySelector('p').offsetWidth > innerWidth * .5;
                    """)
                XCTAssertTrue(columns, context)
                if loaded {
                    let scaled = try await page.check("""
                        const [banner, wide, thumbnail] = [...document.images].map(i => i.getBoundingClientRect());
                        const available = document.images[0].closest('td').clientWidth;
                        return Math.abs(banner.width - Math.min(600, available)) <= 1 &&
                            Math.abs(wide.width - available) <= 1 && thumbnail.width >= 40 &&
                            thumbnail.width <= Math.min(196, innerWidth * .3) + 1 &&
                            Math.abs(banner.height - banner.width / 3) <= 1 &&
                            Math.abs(wide.height - wide.width / 4) <= 1 && Math.abs(thumbnail.width - thumbnail.height) <= 1;
                        """)
                    XCTAssertTrue(scaled, context)
                }
            }
        }
        page.controller.update(pictures: pictures, dark: true, pointSize: 24)
        try await page.wait {
            try await page.check("return getComputedStyle(document.body).fontSize === '24px';")
        }
        let largeTypeFits = try await page.check("""
            const main = document.querySelector('main');
            return innerWidth === 285 && main.scrollWidth <= main.clientWidth && main.innerText.includes('$2,048.00');
            """)
        XCTAssertTrue(largeTypeFits)
        XCTAssertEqual(page.failures, 0)
    }

    @MainActor
    func testLayoutGuttersDoNotShrinkNestedBannersOrTallTickets() async throws {
        let page = Page(#"""
            <table><tr><td>&nbsp;</td><td>
              <table><tr><td><img src="spoke-image://local/0" width="600" alt="Ticket"></td></tr></table>
            </td><td> </td></tr></table>
            <table><tr><td><img src="spoke-image://local/1" width="288" alt="Front"></td>
              <td><img src="spoke-image://local/2" width="288" alt="Back"></td></tr></table>
            """#)
        defer { page.close() }
        page.window.setContentSize(NSSize(width: 665, height: 64))
        page.controller.update(pictures: try [picture(600, height: 3000, index: 0),
                                               picture(288, height: 220, index: 1),
                                               picture(288, height: 220, index: 2)], dark: false, pointSize: 16)
        try await page.loaded()
        for width in [665, 310, 285, 665] {
            page.window.setContentSize(NSSize(width: width, height: 64))
            try await page.wait {
                try await page.check("""
                    const main = document.querySelector('main');
                    return innerWidth === \(width) && document.images.length === 3 &&
                        [...document.images].every(i => !i.hidden && i.naturalWidth > 0) &&
                        Math.ceil(Math.max(main.scrollHeight, main.getBoundingClientRect().height)) === \(page.height);
                    """)
            }
            let metrics = try await page.view.callAsyncJavaScript("""
                const [ticket, front, back] = [...document.images].map(i => i.getBoundingClientRect());
                return { ticket:ticket.width, height:ticket.height, front:front.width, back:back.width,
                         right:back.right, scroll:document.querySelector('main').scrollWidth };
                """, contentWorld: .defaultClient)
            let frame = try XCTUnwrap(metrics as? [String: Double])
            let context = "width \(width), \(frame)"
            XCTAssertGreaterThanOrEqual(try XCTUnwrap(frame["ticket"]), min(580, Double(width) - 2), context)
            XCTAssertGreaterThanOrEqual(try XCTUnwrap(frame["height"]), min(2900, Double(width) * 5 - 10), context)
            for side in ["front", "back"] {
                XCTAssertGreaterThan(try XCTUnwrap(frame[side]), min(240, Double(width) * 0.4), context)
            }
            XCTAssertLessThanOrEqual(try XCTUnwrap(frame["right"]), Double(width) + 1, context)
            XCTAssertLessThanOrEqual(try XCTUnwrap(frame["scroll"]), Double(width), context)
        }
        page.controller.update(pictures: [], dark: true, pointSize: 17)
        page.window.setContentSize(NSSize(width: 560, height: 64))
        try await page.wait { try await page.check("return innerWidth === 560 && !document.images.length;") }
        let labelsFit = try await page.check("""
            const main = document.querySelector('main');
            return main.scrollWidth <= main.clientWidth && main.innerText.includes('Back');
            """)
        XCTAssertTrue(labelsFit)
    }

    @MainActor
    func testReceiptPricesStayWithTheirProductAtLargeType() async throws {
        let page = Page(#"""
            <table><tr><td><img src="spoke-image://local/0" width="88" height="88" alt="Sage notebook"></td>
              <td><strong>Archival linen notebook, refillable cover and pen loop</strong><br>Quantity: 1</td>
              <td style="text-align:right">$32.00</td></tr>
              <tr><td><img src="spoke-image://local/1" width="88" height="88" alt="Refills"></td>
              <td>Ink cartridges, box of six</td><td>$14.50</td></tr></table>
            <table><tr><td>Discount</td><td>−$4.00</td></tr><tr><td>Total refunded</td><td>$42.50</td></tr></table>
            """#)
        defer { page.close() }
        page.controller.update(pictures: try [picture(176, height: 176, index: 0),
                                               picture(176, height: 176, index: 1)], dark: true, pointSize: 24)
        try await page.loaded()
        try await page.wait {
            try await page.check("return document.images.length === 2 && [...document.images].every(i => !i.hidden);")
        }
        let narrow = try await page.check("""
            const [items, totals] = document.querySelectorAll('table');
            const main = document.querySelector('main');
            return main.scrollWidth <= main.clientWidth &&
                [...items.rows].every(row => {
                    const [photo, name, price] = [...row.cells].map(c => c.getBoundingClientRect());
                    return photo.width > 56 && name.width > innerWidth * .6 &&
                        price.top >= name.bottom - 1 && Math.abs(price.left - name.left) < 1;
                }) && totals.rows[1].cells[1].textContent === '$42.50' &&
                totals.rows[1].cells[0].offsetTop === totals.rows[1].cells[1].offsetTop;
            """)
        XCTAssertTrue(narrow)
        page.window.setContentSize(NSSize(width: 720, height: 80))
        try await page.wait { try await page.check("return innerWidth === 720;") }
        let wide = try await page.check("""
            return [...document.querySelector('table').rows].every(row =>
                row.cells[1].offsetTop === row.cells[2].offsetTop &&
                row.cells[2].getBoundingClientRect().left >= row.cells[1].getBoundingClientRect().right - 1);
            """)
        XCTAssertTrue(wide)
    }

    @MainActor
    func testCompactProductsKeepHeadingsAndTotalsWithoutBreakingLongNamesIntoLetters() async throws {
        let page = Page(#"""
            <table>
              <thead><tr><th></th><th>Description</th><th>Qty</th><th>Total</th></tr></thead>
              <tbody><tr>
                <td><img src="spoke-image://local/0" alt="Sage" width="88"></td>
                <td><a data-spoke-link="1">Archival linen notebook, refillable cover and pen loop</a></td>
                <td>2</td><td style="text-align:right">CA$32.00</td>
              </tr></tbody>
              <tfoot><tr><td colspan="3">Discount</td><td>−CA$2.00</td></tr>
                <tr><td colspan="3">Total refunded</td><td>CA$1,230.00</td></tr></tfoot>
            </table>
            <table><tr><td><img src="spoke-image://local/1" alt="Ink" width="88"></td>
              <td>Ink cartridge refills</td><td>CA$14.50</td></tr>
              <tr><td colspan="2">Amount paid</td><td>CA$14.50</td></tr></table>
            """#, links: [1])
        defer { page.close() }
        page.controller.update(pictures: [], dark: true, pointSize: 24)
        try await page.loaded()
        let compact = try await page.check("""
            const [invoice, receipt] = document.querySelectorAll('table');
            const [,name,qty,cost] = invoice.rows[1].cells;
            const [label, total] = invoice.rows[3].cells;
            const [,item,unit] = receipt.rows[0].cells;
            const main = document.querySelector('main');
            return main.scrollWidth <= main.clientWidth &&
                name.offsetWidth >= innerWidth * .6 && name.querySelector('[role=link]')?.tabIndex === 0 &&
                name.dataset.label === 'Description' && qty.dataset.label === 'Qty' && cost.dataset.label === 'Total' &&
                qty.getBoundingClientRect().top >= name.getBoundingClientRect().bottom - 1 &&
                cost.getBoundingClientRect().top >= qty.getBoundingClientRect().bottom - 1 &&
                total.textContent === 'CA$1,230.00' && label.offsetTop === total.offsetTop &&
                total.querySelector('span').getBoundingClientRect().right <= innerWidth + 1 &&
                total.getBoundingClientRect().left >= label.getBoundingClientRect().right &&
                unit.getBoundingClientRect().top >= item.getBoundingClientRect().bottom - 1 &&
                receipt.rows[1].cells[0].offsetTop === receipt.rows[1].cells[1].offsetTop;
            """)
        XCTAssertTrue(compact)
        page.window.setContentSize(NSSize(width: 780, height: 100))
        try await page.wait { try await page.check("return innerWidth === 780;") }
        let wide = try await page.check("""
            const t = document.querySelector('table');
            return t.rows[0].cells[3].offsetLeft === t.rows[1].cells[3].offsetLeft &&
                t.rows[1].cells[1].offsetTop === t.rows[1].cells[3].offsetTop &&
                t.rows[3].cells[0].colSpan === 3 && t.rows[3].cells[1].offsetLeft === t.rows[1].cells[3].offsetLeft;
            """)
        XCTAssertTrue(wide)
    }

    @MainActor
    func testOfflineProductNamesHaveRoomAndLinkedCaptionsRemainUsable() async throws {
        let page = Page(#"""
            <table>
              <tr><td><img src="spoke-image://local/0" width="88" alt="Archival linen notebook, refillable cover"></td>
                <td><strong>Archival linen notebook, refillable cover</strong><br>Quantity 1</td><td>$32.00</td></tr>
              <tr><td><a data-spoke-link="1"><img src="spoke-image://local/1" width="88" alt="Bottle of blue ink"></a></td>
                <td>Bottle of blue ink</td><td>$8.00</td></tr>
              <tr><td><img src="spoke-image://local/2" width="88"></td>
                <td>Spare nib</td><td>$2.50</td></tr>
              <tr><td colspan="2">Total</td><td>$42.50</td></tr>
            </table>
            """#, links: [1])
        defer { page.close() }
        page.controller.update(pictures: [], dark: true, pointSize: 24)
        try await page.loaded()
        let photo = try picture(176, height: 176, index: 0)
        for loaded in [false, true, false] {
            page.controller.update(pictures: loaded ? [photo] : [], dark: true, pointSize: 24)
            try await page.wait {
                try await page.check("""
                    return document.images.length === \(loaded ? 1 : 0) &&
                        [...document.images].every(i => !i.hidden && i.naturalWidth);
                    """)
            }
            try await page.assertReceiptLink("photo shown \(loaded)", """
                const [first, second, third, last] = main.querySelector('table').rows;
                checkCaption('Bottle of blue ink');
                check(second.contains(link), 'link row', link.closest('tr')?.rowIndex);
                check(main.innerText.split('Archival linen notebook').length === 2, 'receipt text', main.innerText);
                check(second.cells[1].offsetWidth > innerWidth * .85, 'ink width', second.cells[1].offsetWidth);
                check(third.cells[1].offsetWidth > innerWidth * .85, 'nib width', third.cells[1].offsetWidth);
                check(last.cells[0].offsetTop === last.cells[1].offsetTop, 'total tops',
                      [last.cells[0].offsetTop, last.cells[1].offsetTop]);
                const photo = document.images[0], name = first.cells[1];
                if (photo) {
                    check(photo.offsetWidth >= 56, 'photo width', photo.offsetWidth);
                    check(photo.alt === 'Archival linen notebook, refillable cover', 'photo alt', photo.alt);
                    check(name.offsetLeft >= photo.offsetWidth, 'name left/photo width', [name.offsetLeft, photo.offsetWidth]);
                } else {
                    check(name.offsetWidth > innerWidth * .85, 'notebook width', name.offsetWidth);
                }
                """)
        }
    }

    @MainActor
    func testUnlabelledThumbnailKeepsItsReviewLinkAcrossImageChanges() async throws {
        let page = Page(#"""
            <table><tr><td><a data-spoke-link="0"><img src="spoke-image://local/0" width="88" alt=""></a></td>
              <td>Blue ink</td><td>$8.00</td></tr>
              <tr><td colspan="2">Total</td><td>$8.00</td></tr></table>
            """#, links: [0])
        defer { page.close() }
        try await page.loaded()
        let offline = """
            const [item, total] = main.querySelector('table').rows;
            checkCaption('Review link');
            check(item.contains(link), 'link row', link.closest('tr')?.rowIndex);
            const bottom = label.getBoundingClientRect().bottom, top = item.cells[1].getBoundingClientRect().top;
            check(bottom <= top + 1, 'caption bottom/item top', [bottom, top]);
            check(item.cells[1].offsetWidth > innerWidth * .85, 'item width', item.cells[1].offsetWidth);
            const [title, amount] = total.cells;
            check(title.innerText === 'Total' && amount.innerText === '$8.00',
                  'total text', [title.innerText, amount.innerText]);
            check(title.offsetTop === amount.offsetTop, 'total tops', [title.offsetTop, amount.offsetTop]);
            """
        try await page.assertReceiptLink("blocked", offline)
        let focused = """
            const active = document.activeElement;
            check(active === link, 'focused element', [active?.localName, active?.getAttribute('role')]);
            """
        // An unknown local URL fails in the scheme handler. Inspect the pending
        // image in the same turn, before WebKit can deliver the error.
        try await page.assertReceiptLink("pending", """
            link.focus();
            window.updateLetter({0:{url:'spoke-image://local/missing',width:88,height:88}}, true, 24);
            const pending = document.images[0];
            check(pending?.hidden && pending.alt === '', 'pending hidden/alt', [pending?.hidden, pending?.alt]);
            \(offline)
            \(focused)
            """)
        try await page.wait { try await page.check("return !document.images.length;") }
        try await page.assertReceiptLink("failed", offline + focused)
        page.controller.update(pictures: try [picture(176, height: 176, index: 0)], dark: true, pointSize: 24)
        try await page.wait {
            try await page.check("return document.images[0]?.naturalWidth === 176 && !document.images[0].hidden;")
        }
        try await page.assertReceiptLink("loaded", """
            \(focused)
            check(link.getAttribute('aria-label') === 'Review link', 'link name', link.getAttribute('aria-label'));
            check(!link.innerText.includes('Review link'), 'link text', link.innerText);
            check(link.querySelector('img')?.alt === '', 'image alt', link.querySelector('img')?.alt);
            check(document.images[0].offsetWidth >= 56, 'image width', document.images[0].offsetWidth);
            """)
        page.controller.update(pictures: [], dark: true, pointSize: 24)
        try await page.wait { try await page.check("return !document.images.length;") }
        try await page.assertReceiptLink("revoked", offline + focused)
        XCTAssertEqual(page.failures, 0)
    }

    @MainActor
    func testReviewFallbackAppearsOnceOnlyForValidLinksWithoutTextOrCaptions() async throws {
        let page = Page(#"""
            <a data-spoke-link="0">&nbsp;<span><img src="spoke-image://local/0" alt=" "></span><img src="spoke-image://local/1"></a>
            <a data-spoke-link="1"><img src="spoke-image://local/2"><strong>Receipt</strong></a>
            <a data-spoke-link="2"><img src="spoke-image://local/3"><img src="spoke-image://local/4" alt="Ink bottle"></a>
            <a data-spoke-link="3"><img src="spoke-image://local/5"></a>
            <img src="spoke-image://local/6" alt="">
            """#, links: [0, 1, 2])
        defer { page.close() }
        try await page.loaded()
        let labels = try await page.check("""
            const main = document.querySelector('main');
            const links = [...main.querySelectorAll('[role=link]')];
            const named = links[2].querySelector('.picture:not([hidden])>span');
            return links.map(link => link.innerText.trim()).join('|') === 'Review link|Receipt|Ink bottle' &&
                getComputedStyle(named).color === getComputedStyle(links[2]).color &&
                getComputedStyle(named).textDecorationLine.includes('underline') &&
                links.slice(1).every(link => !link.hasAttribute('aria-label')) &&
                main.querySelectorAll('.picture:not([hidden])').length === 2 &&
                main.innerText.split('Review link').length === 2;
            """)
        XCTAssertTrue(labels)
    }

    @MainActor
    func testPhotosInSingleCellWrappersKeepTheirColumnAndLink() async throws {
        let page = Page(#"""
            <table>
              <tr><td><table><tr><td><a data-spoke-link="0"><img src="spoke-image://local/0" width="88" alt="Sage notebook"></a></td></tr></table></td>
                  <td>&nbsp;</td><td>Archival linen notebook with a refillable cover and pen loop</td><td>CA$32.00</td></tr>
              <tr><td><table><tr><td><img src="spoke-image://local/1" width="88" alt="Blue refills"></td></tr></table></td>
                  <td> </td><td>Ink cartridges, box of six</td><td>CA$14.50</td></tr>
            </table>
            """#, links: [0])
        defer { page.close() }
        let photos = try [picture(176, height: 176, index: 0), picture(176, height: 176, index: 1)]
        try await page.loaded()
        for loaded in [false, true, false] {
            page.controller.update(pictures: loaded ? photos : [], dark: loaded, pointSize: 24)
            try await page.wait {
                try await page.check("""
                    return document.images.length === \(loaded ? 2 : 0) &&
                        [...document.images].every(i => !i.hidden && i.naturalWidth);
                    """)
            }
            for width in [665, 285] {
                page.window.setContentSize(NSSize(width: width, height: 64))
                try await page.wait { try await page.check("return innerWidth === \(width);") }
                let visible = try await page.check("""
                    const main = document.querySelector('main');
                    const rows = [...main.querySelector('table').rows];
                    return main.scrollWidth <= main.clientWidth && main.querySelector('[role=link] .picture') &&
                        rows.length === 2 && rows.every(row => {
                            const art = row.querySelector('img, .picture').getBoundingClientRect();
                            const name = row.cells[row.cells.length - 2].getBoundingClientRect();
                            const price = row.cells[row.cells.length - 1].getBoundingClientRect();
                            const above = !document.images.length && innerWidth <= 500;
                            return (above ? art.width > innerWidth * .8 && art.bottom <= name.top + 1 :
                                    art.width >= 56 && art.right <= name.left + 1) &&
                                (innerWidth > 500 ? price.left >= name.right - 1 :
                                    price.top >= name.bottom - 1 && name.width > innerWidth * .6);
                        }) && (document.images.length > 0 || main.innerText.includes('Sage notebook'));
                    """)
                XCTAssertTrue(visible, "width \(width), loaded \(loaded)")
            }
        }
    }

    @MainActor
    func testCatalogPhotosAndCaptionsFitTheSameColumns() async throws {
        let page = Page(#"""
            <table>
              <tr><td><img src="spoke-image://local/0" width="280" alt="Sage"></td>
                  <td><img src="spoke-image://local/1" width="280" alt="Refills"></td></tr>
              <tr><td>Sage notebook<br>$32.00</td><td>Ink cartridges, box of six<br>$14.50</td></tr>
            </table>
            """#)
        defer { page.close() }
        try await page.loaded()
        let photos = try [picture(280, height: 280, index: 0), picture(280, height: 280, index: 1)]
        for loaded in [false, true] {
            page.controller.update(pictures: loaded ? photos : [], dark: loaded, pointSize: 24)
            try await page.wait {
                try await page.check("""
                    return document.images.length === \(loaded ? 2 : 0) &&
                        [...document.images].every(i => !i.hidden && i.naturalWidth);
                    """)
            }
            for width in [285, 560, 310] {
                page.window.setContentSize(NSSize(width: width, height: 64))
                try await page.wait { try await page.check("return innerWidth === \(width);") }
                let aligned = try await page.check("""
                    const main = document.querySelector('main');
                    const [photos, captions] = main.querySelector('table').rows;
                    return main.scrollWidth <= main.clientWidth && [...photos.cells].every((cell, i) => {
                        const image = cell.querySelector('.picture').getBoundingClientRect();
                        const caption = captions.cells[i].getBoundingClientRect();
                        return image.width >= innerWidth * .4 && image.right <= caption.right + 1 &&
                            image.left >= caption.left - 1 && image.right <= innerWidth + 1;
                    });
                    """)
                XCTAssertTrue(aligned, "width \(width), loaded \(loaded)")
            }
        }
    }

    @MainActor
    func testNestedCatalogPhotosUseTheirWholeColumnAndMixedRowsKeepRoomForText() async throws {
        let page = Page(#"""
            <table><tr>
              <td><table><tr><td><img src="spoke-image://local/0" width="280" alt="Sage"></td></tr>
                         <tr><td>Notebook</td></tr></table></td>
              <td><table><tr><td><img src="spoke-image://local/1" width="280" alt="Ink"></td></tr>
                         <tr><td>Refills</td></tr></table></td>
            </tr></table>
            <table>
              <tr><td><img src="spoke-image://local/2" width="62" alt="Case"></td>
                  <td>Waxed canvas pencil case <img src="spoke-image://local/3" width="20" alt="New"></td></tr>
              <tr><td><img src="spoke-image://local/4" width="62" alt="Clips"></td><td>Box of clips</td></tr>
            </table>
            """#)
        defer { page.close() }
        page.window.setContentSize(NSSize(width: 560, height: 64))
        try await page.loaded()
        let photos = try [280, 280, 62, 20, 62].enumerated().map {
            try picture($0.element, height: $0.element, index: $0.offset)
        }
        for loaded in [false, true] {
            page.controller.update(pictures: loaded ? photos : [], dark: loaded, pointSize: 16)
            try await page.wait {
                try await page.check("""
                    return innerWidth === 560 && document.images.length === \(loaded ? 5 : 0) &&
                        [...document.images].every(i => !i.hidden && i.naturalWidth);
                    """)
            }
            let sized = try await page.check("""
                const main = document.querySelector('main');
                const [a,b,thumb,badge] = main.querySelectorAll('.picture');
                return main.scrollWidth <= main.clientWidth && a.offsetWidth > 220 && b.offsetWidth > 220 &&
                    thumb.offsetWidth <= \(loaded ? 62 : 96) && badge.closest('td').offsetWidth > innerWidth * .6;
                """)
            XCTAssertTrue(sized, "loaded \(loaded)")
        }
    }

    @MainActor
    func testRefundKeepsPicturesLabelsAndSpanningTotalsTogetherAtPhoneWidths() async throws {
        let page = Page(#"""
            <table><caption>Items returned</caption>
              <thead><tr><th>Item</th><th>Quantity</th><th>Refund</th></tr></thead>
              <tbody><tr><td><a data-spoke-link="1"><img src="spoke-image://local/0" width="86" alt="Sage">Archival linen notebook</a></td>
                <td>2</td><td>$64.00</td></tr></tbody>
              <tfoot><tr><td colspan="2">Tax</td><td>$5.40</td></tr>
                <tr><td colspan="2"><strong>Total</strong></td><td><strong>$69.40</strong></td></tr></tfoot>
            </table>
            """#, links: [1])
        defer { page.close() }
        page.controller.update(pictures: [], dark: true, pointSize: 24)
        try await page.loaded()
        let photo = try picture(172, height: 172, index: 0)
        for loaded in [false, true, false] {
            page.controller.update(pictures: loaded ? [photo] : [], dark: true, pointSize: 24)
            try await page.wait {
                try await page.check("""
                    return document.images.length === \(loaded ? 1 : 0) &&
                        [...document.images].every(i => !i.hidden && i.naturalWidth > 0);
                    """)
            }
            try await page.assertReceiptLink("Refund photo shown \(loaded)", """
                const table = document.querySelector('table');
                const [name, qty, cost] = table.rows[1].cells;
                const [totalLabel, total] = table.rows[3].cells;
                const title = link.innerText.trim().replace(/\\s+/g, ' ');
                check(table.caption.innerText.trim() === 'Items returned', 'caption', table.caption.innerText);
                check(name.offsetWidth >= innerWidth - 2, 'item width', name.offsetWidth);
                check(name.contains(link) && link.tabIndex === 0, 'item link', link.tabIndex);
                check(title.includes('Archival linen notebook'), 'item name', title);
                check(title.includes('Sage') !== \(loaded) && (label.offsetHeight > 0) !== \(loaded),
                      'fallback', [title, label.offsetHeight]);
                const quantity = qty.querySelector(':scope > div');
                check(qty.dataset.label === 'Quantity' && quantity?.innerText.trim() === '2' && quantity.offsetHeight > 0,
                      'quantity', [qty.dataset.label, qty.innerText]);
                check(cost.dataset.label === 'Refund' && cost.innerText.trim() === '$64.00',
                      'refund', [cost.dataset.label, cost.innerText]);
                const tops = [name, qty, cost, totalLabel, total].map(c => c.getBoundingClientRect().top);
                check(tops[0] < tops[1] && tops[1] < tops[2] && tops[2] < tops[3], 'item rows', tops);
                check(Math.abs(tops[3] - tops[4]) < 1, 'total row', tops);
                check(totalLabel.innerText.trim() === 'Total' && total.innerText.trim() === '$69.40',
                      'total', [totalLabel.innerText, total.innerText]);
                const right = cell => cell.querySelector('.amount').getBoundingClientRect().right;
                check(Math.abs(right(cost) - right(total)) < 2, 'amount edges', [right(cost), right(total)]);
                check(document.body.scrollWidth <= innerWidth, 'page width', document.body.scrollWidth);
                """)
        }
        page.window.setContentSize(NSSize(width: 960, height: 150))
        try await page.wait { try await page.check("return innerWidth === 960;") }
        let wide = try await page.check("""
            const rows = document.querySelector('table').rows;
            return rows[1].cells[0].offsetTop === rows[1].cells[2].offsetTop &&
                rows[1].cells[2].offsetLeft === rows[3].cells[1].offsetLeft && rows[3].cells[0].colSpan === 2;
            """)
        XCTAssertTrue(wide)
    }

    @MainActor
    func testOrderLinesKeepPicturesNearNamesAndAlignAmountsAsTheReaderResizes() async throws {
        let page = Page(#"""
            <table><thead><tr><th>Item</th><th>Quantity</th><th>Refund</th></tr></thead>
            <tbody><tr><td><a data-spoke-link="1"><img src="spoke-image://local/0" width="86"
                alt="Sage"><br>Linen notebook</a></td><td>2</td><td>$64.00</td></tr></tbody>
            <tfoot><tr><th colspan="2">Shipping</th><td>Free</td></tr>
              <tr><td></td><td>Tax</td><td>$4.30</td></tr>
              <tr><th colspan="2">Total</th><td><strong>$68.30</strong></td></tr></tfoot></table>
            """#, links: [1])
        defer { page.close() }
        try await page.loaded()
        let photo = try picture(172, height: 172, index: 0)
        for (width, loaded) in [(340, false), (736, true), (340, true), (736, false)] {
            page.window.setContentSize(NSSize(width: CGFloat(width), height: 140))
            page.controller.update(pictures: loaded ? [photo] : [], dark: true, pointSize: 16)
            try await page.wait {
                try await page.check("""
                    return innerWidth === \(width) && document.images.length === \(loaded ? 1 : 0) &&
                        [...document.images].every(i => !i.hidden && i.naturalWidth > 0);
                    """)
            }
            try await page.assertReceiptLink("Order width \(width), photo \(loaded)", """
                const rect = node => {
                    const range = document.createRange();
                    range.selectNodeContents(node);
                    return range.getBoundingClientRect();
                };
                const art = picture.getBoundingClientRect(), name = rect(link.lastChild);
                const beside = name.left > art.right && Math.abs(name.top - art.top) < 10;
                const below = name.top >= art.bottom && name.top - art.bottom < 10;
                check(\(loaded) ? beside : below, 'photo and name', [art.toJSON(), name.toJSON()]);
                check(document.body.scrollWidth <= innerWidth, 'width', document.body.scrollWidth);
                const [header, item, ...footer] = document.querySelector('table').rows;
                const prices = [item.cells[2].querySelector('.amount'), ...footer.map(r => r.cells[r.cells.length-1])];
                if (innerWidth > 600) {
                    prices.push(header.cells[2]);
                    const labels = footer.map(r => rect(r.cells[r.cells.length-2]).right);
                    check(Math.max(...labels) - Math.min(...labels) < 2, 'summary labels', labels);
                }
                const edges = prices.map(p => rect(p).right);
                check(Math.max(...edges) - Math.min(...edges) < 2, 'amounts', edges);
                """)
        }
    }

    @MainActor
    func testOnlyTheBreakBetweenALeadingPhotoAndItsNameCanCollapse() async throws {
        let page = Page(#"""
            <table><tr><th>Item</th><th>Qty</th><th>Price</th></tr>
              <tr><td><a data-spoke-link="1"><img src="spoke-image://local/0" alt="Pens"
                width="56" height="56"></a> <br>Fine point pens<br>Black</td><td>2</td><td>$6.00</td></tr>
              <tr><td><img src="spoke-image://local/1" alt="Book" width="86"> Linen notebook<br>Sage, A5</td>
                <td>1</td><td>$10.00</td></tr>
              <tr><td>Large <img src="spoke-image://local/2" alt="Box" width="16"><br>Gift box</td>
                <td>1</td><td>Free</td></tr></table>
            """#, links: [1])
        defer { page.close() }
        try await page.loaded()
        let photos = try (0..<3).map { try picture(172, height: 172, index: $0) }
        for (width, loaded) in [(736, false), (340, false), (736, true), (340, true)] {
            page.window.setContentSize(NSSize(width: CGFloat(width), height: 140))
            page.controller.update(pictures: loaded ? photos : [], dark: false, pointSize: 16)
            try await page.wait {
                try await page.check("""
                    return innerWidth === \(width) && document.images.length === \(loaded ? 3 : 0) &&
                        [...document.images].every(i => !i.hidden && i.naturalWidth > 0);
                    """)
            }
            try await page.assertReceiptLink("Line breaks at \(width), loaded \(loaded)", """
                const [,pens,book,box] = [...main.querySelector('table').rows].map(r => r.cells[0]);
                const shown = br => getComputedStyle(br).display !== 'none';
                const [before, after] = pens.querySelectorAll('br');
                check(!shown(before) && shown(after), 'name breaks', pens.innerText);
                check(book.innerText.includes('Linen notebook\\nSage, A5'), 'description', book.innerText);
                check(shown(box.querySelector('br')), 'after inline icon', box.innerText);
                if (!\(loaded)) check(label.offsetHeight < 35, 'offline label', label.offsetHeight);
                check(link.tabIndex === 0, 'photo link', link.tabIndex);
                """)
        }
    }

    @MainActor
    func testWideStatementKeepsPhotoColumnsAndAlignsMixedPrices() async throws {
        let page = Page(#"""
            <table><tr><th>Photo</th><th>Product</th><th style="text-align:left"><p style="text-align:left">Refund</p></th></tr>
              <tr><td><a data-spoke-link="1"><img src="spoke-image://local/0" alt="Sage linen notebook with elastic band" width="86"></a></td>
                <td>Linen notebook with a refillable cover</td><td style="text-align:left">$64.00</td></tr>
              <tr><td></td><td>Gift wrap</td><td><div style="text-align:center">Included</div></td></tr>
              <tr><th colspan="2">Total</th><td>$64.00</td></tr></table>
            <table><tr><th>Speaker</th><th>Session</th><th>Room</th></tr>
              <tr><td><img src="spoke-image://local/1" width="180" alt="Mina"><br>Mina Park</td>
                <td>Opening talk</td><td>204</td></tr></table>
            """#, links: [1])
        defer { page.close() }
        page.window.setContentSize(NSSize(width: 736, height: 220))
        page.controller.update(pictures: try (0..<2).map { try picture(360, height: 360, index: $0) },
                               dark: true, pointSize: 16)
        try await page.loaded()
        try await page.wait {
            try await page.check("""
                return innerWidth === 736 && document.images.length === 2 &&
                    [...document.images].every(i => !i.hidden && i.naturalWidth > 0);
                """)
        }
        try await page.assertReceiptLink("Wide photo columns", """
            const [order,schedule] = main.querySelectorAll('table');
            check(picture.offsetWidth >= 76, 'photo', picture.offsetWidth);
            const portrait = schedule.querySelector('.picture');
            check(portrait.offsetWidth > 130 && getComputedStyle(portrait).float === 'none',
                  'portrait', portrait.offsetWidth);
            const edges = [...order.rows].map(row => {
                const range = document.createRange();
                let value = row.lastElementChild;
                while (value.firstElementChild) value = value.firstElementChild;
                range.selectNodeContents(value);
                return range.getBoundingClientRect().right;
            });
            check(Math.max(...edges) - Math.min(...edges) < 2, 'price edges', edges);
            check(main.scrollWidth <= main.clientWidth, 'width', main.scrollWidth);
            """)
        page.controller.update(pictures: [], dark: false, pointSize: 16)
        page.window.setContentSize(NSSize(width: 340, height: 220))
        try await page.wait { try await page.check("return innerWidth === 340 && !document.images.length;") }
        try await page.assertReceiptLink("Narrow photo without a picture", """
            checkCaption('Sage linen notebook with elastic band');
            check(getComputedStyle(label).textAlign === 'start', 'alignment', getComputedStyle(label).textAlign);
            """)
    }

    @MainActor
    func testSelectingAnAmountPreservesRaisedDigitsAndTheOriginalLink() async throws {
        let page = Page(#"""
            <table><tr><th>Item</th><th>Qty</th><th>Price</th></tr>
              <tr><td>Tea</td><td>1</td><td style="font-size:24px;">$19<sup style="font-size:14px;"><a data-spoke-link="1"><b style="font-size:12px;">9</b>9</a></sup></td></tr>
              <tr><th colspan="2">Total</th><td>$19<sup>99</sup></td></tr></table>
            <p>H<sub>2</sub>O, 3m<sup>2</sup>, 1<sup>st</sup> and 1999</p>
            <p>$2<sup><b>9</b>9/lb</sup>, $19<sup>99*</sup>, $19<sup>99<sup>1</sup></sup>, H<sub>2a</sub></p>
            """#, links: [1])
        defer { page.close() }
        try await page.loaded()
        let readable = try await page.check("""
            const price = document.querySelector('table').rows[1].cells[2];
            const link = price.querySelector('[role=link]');
            const exp = price.querySelector('sup');
            const selection = getSelection();
            const mixed = document.querySelectorAll('p')[1];
            selection.selectAllChildren(mixed);
            const copied = selection.toString().trim();
            selection.selectAllChildren(price.querySelector('div'));
            return selection.toString().trim() === '$19⁹⁹' &&
                   copied === '$2⁹⁹/lb, $19⁹⁹*, $19⁹⁹¹, H₂a' &&
                   getComputedStyle(mixed.querySelector('sup sup')).verticalAlign === 'super' &&
                   getComputedStyle(mixed.querySelector('sub sub')).verticalAlign === 'sub' &&
                   link.tabIndex === 0 && link.querySelector('b').textContent === '⁹' &&
                   getComputedStyle(link.querySelector('b')).fontSize === getComputedStyle(price).fontSize &&
                   getComputedStyle(exp).verticalAlign === 'baseline' &&
                   document.querySelector('tr.summary td').innerText === '$19⁹⁹' &&
                   document.querySelector('p').innerText === 'H₂O, 3m², 1st and 1999' &&
                   getComputedStyle(document.querySelector('p sup:last-of-type')).verticalAlign === 'super';
            """)
        XCTAssertTrue(readable)
    }

    @MainActor
    func testMixedScriptsBoundTheExtraMarkupWithoutTruncatingText() async throws {
        let fragment = "<sup>" + String(repeating: "1a", count: 4_000) + "</sup>"
        let page = Page(fragment)
        defer { page.close() }
        try await page.loaded()
        let intact = try await page.check("""
            const label = document.querySelector('sup');
            return label.textContent === '¹a'.repeat(4000) && label.childElementCount <= 512;
            """)
        XCTAssertTrue(intact)
    }

    @MainActor
    func testPaddedAndTextTotalsKeepTheirOwnLabels() async throws {
        let page = Page("""
            <table><tr><th>Item</th><th>Quantity</th><th>Refund</th></tr>
              <tr><td>Notebook</td><td>2</td><td>$64.00</td></tr>
              <tr><td>Gift wrap</td><td></td><td>$0.00</td></tr>
              <tr><td>&nbsp;</td><td>Tax</td><td>$5.40</td></tr>
              <tr><td></td><td><strong>Total</strong></td><td><strong>$69.40</strong></td></tr></table>
            <table><tr><th>Item</th><th>Unit price</th><th>Quantity</th><th>Refund</th></tr>
              <tr><td>Ink</td><td>$8.00</td><td>2</td><td>$16.00</td></tr>
              <tr><td colspan="3">Shipping</td><td>Free</td></tr>
              <tr><td></td><td>Handling</td><td></td><td>$1.00</td></tr>
              <tr><td colspan="3">Total</td><td>CA$1,234.56 CAD</td></tr></table>
            """)
        defer { page.close() }
        page.controller.update(pictures: [], dark: true, pointSize: 24)
        try await page.loaded()
        let compact = try await page.check("""
            const [small, large] = document.querySelectorAll('table');
            const pair = (row, name, value) => {
                const cells = [...row.cells].filter(cell => cell.offsetWidth);
                return cells.length === 2 && !row.querySelector('[data-label]') &&
                    cells[0].innerText === name && cells[1].innerText === value &&
                    cells[0].offsetTop === cells[1].offsetTop && cells[0].offsetLeft < 2 &&
                    cells[1].getBoundingClientRect().right >= innerWidth - 2;
            };
            return small.rows[2].cells[1].dataset.label === 'Quantity' &&
                pair(small.rows[3], 'Tax', '$5.40') && pair(small.rows[4], 'Total', '$69.40') &&
                large.rows[1].cells[2].dataset.label === 'Quantity' &&
                pair(large.rows[2], 'Shipping', 'Free') && pair(large.rows[3], 'Handling', '$1.00') &&
                pair(large.rows[4], 'Total', 'CA$1,234.56 CAD') && document.body.scrollWidth <= innerWidth;
            """)
        XCTAssertTrue(compact)
        page.window.setContentSize(NSSize(width: 960, height: 150))
        try await page.wait { try await page.check("return innerWidth === 960;") }
        let wide = try await page.check("""
            const [small, large] = document.querySelectorAll('table');
            return small.rows[3].cells[1].offsetLeft === small.rows[1].cells[1].offsetLeft &&
                large.rows[3].cells[3].offsetLeft === large.rows[1].cells[3].offsetLeft;
            """)
        XCTAssertTrue(wide)
    }

    @MainActor
    func testSparseStatementsKeepDebitAndCreditWhileTotalsUseTheirOwnLabels() async throws {
        let page = Page("""
            <table><tr><th>Date</th><th>Memo</th><th>Debit</th><th>Credit</th></tr>
              <tr><td>Jan 4</td><td>Paper</td><td>CAD 5</td><td></td></tr>
              <tr><td></td><td>Refund</td><td></td><td>CAD 12</td></tr>
              <tr><td></td><td>Tax</td><td>CAD 2</td><td></td></tr></table>
            <table><tr><th>Item</th><th>Qty</th><th>Price</th></tr>
              <tr><td>Tea</td><td>2</td><td>$6</td></tr>
              <tr><td></td><td>1</td><td>$3</td></tr>
              <tr><td>Total</td><td></td><td>$9</td></tr></table>
            <table><tr><th>Item</th><th>Qty</th><th>Price</th></tr>
              <tr><td>Ink</td><td>1</td><td>$9</td></tr>
              <tr><td>Paid by card</td><td>Total</td><td>$9</td></tr></table>
            """)
        defer { page.close() }
        try await page.loaded()
        let fieldNames = try await page.check("""
            const [bank, receipt, mixed] = document.querySelectorAll('table');
            return bank.rows[2].cells[3].dataset.label === 'Credit' &&
                bank.rows[3].cells[2].dataset.label === 'Debit' &&
                bank.rows[2].cells[1].dataset.label === 'Memo' &&
                !bank.rows[2].cells[0].offsetWidth && !bank.rows[2].cells[2].offsetWidth &&
                receipt.rows[2].cells[1].dataset.label === 'Qty' &&
                receipt.rows[3].classList.contains('summary') && !receipt.rows[3].querySelector('[data-label]') &&
                !mixed.rows[2].querySelector('[data-label]') && mixed.innerText.includes('Paid by card') &&
                document.body.scrollWidth <= innerWidth;
            """)
        XCTAssertTrue(fieldNames)
    }

    @MainActor
    func testStatementTotalsStayWithTheirAmountColumnAfterNumericReferences() async throws {
        let page = Page("""
            <table><tr><th>Date</th><th>Ref</th><th>Debit</th><th>Credit</th></tr>
              <tr><td>Jan 4</td><td>1042</td><td>$8</td><td></td></tr>
              <tr><td>Jan 5</td><td>1043</td><td></td><td>$4</td></tr>
              <tr><td></td><td>Tax</td><td></td><td>$2</td></tr>
              <tfoot><tr><td>Total</td><td></td><td>$8</td><td></td></tr>
              <tr><td>Total</td><td></td><td></td><td>$6</td></tr></tfoot></table>
            """)
        defer { page.close() }
        try await page.loaded()
        let labelled = try await page.check("""
            const rows = document.querySelector('table').rows;
            const debit = rows[4].cells[2], credit = rows[5].cells[3];
            return rows[3].cells[3].dataset.label === 'Credit' && debit.dataset.label === 'Debit' &&
                credit.dataset.label === 'Credit' && debit.innerText.trim() === '$8' &&
                credit.innerText.trim() === '$6' && debit.offsetHeight && credit.offsetHeight &&
                document.body.scrollWidth <= innerWidth;
            """)
        XCTAssertTrue(labelled)
    }

    @MainActor
    func testReceiptFooterHeadingsStayWithTheirAmountWhenTheWindowChangesSize() async throws {
        let page = Page("""
            <table><thead><tr><td><b>Item</b></td><td>Qty</td><td>Price</td></tr></thead>
              <tbody><tr><td>Ink</td><td>1</td><td>9,00 €</td></tr></tbody>
              <tfoot><tr><th colspan="2">Livraison</th><td>Free</td></tr>
              <tr><td></td><th>Total TTC</th><td>9,00 €</td></tr></tfoot></table>
            """)
        defer { page.close() }
        page.controller.update(pictures: [], dark: true, pointSize: 23)
        try await page.loaded()
        let compact = try await page.check("""
            const table = document.querySelector('table');
            const pair = row => {
                const cells = [...row.cells].filter(cell => cell.offsetWidth);
                return cells.length === 2 && row.classList.contains('summary') &&
                    !row.querySelector('[data-label]') && cells[0].offsetTop === cells[1].offsetTop &&
                    cells[0].offsetLeft < 2 && cells[1].getBoundingClientRect().right >= innerWidth - 2;
            };
            return table.rows[1].cells[1].dataset.label === 'Qty' &&
                pair(table.rows[2]) && pair(table.rows[3]) && document.body.scrollWidth <= innerWidth;
            """)
        XCTAssertTrue(compact)
        page.window.setContentSize(NSSize(width: 960, height: 180))
        try await page.wait { try await page.check("return innerWidth === 960;") }
        let wide = try await page.check("""
            const rows = document.querySelector('table').rows;
            return rows[3].cells[1].offsetLeft === rows[1].cells[1].offsetLeft &&
                rows[2].cells[1].offsetLeft === rows[1].cells[2].offsetLeft &&
                rows[0].cells[0].innerText === 'Item';
            """)
        XCTAssertTrue(wide)
    }

    @MainActor
    func testMixedTableRowsAreNeverGivenUnrelatedHeadings() async throws {
        let page = Page("""
            <table><tr><th>Title</th><th>Count</th><th>Amount</th></tr>
              <tr><td>Paper</td><td>3</td><td>$12</td></tr>
              <tr><td colspan="2">Section</td><td>$8</td></tr>
              <tr><td>Ink</td><td>1</td><td>$8</td></tr></table>
            """)
        defer { page.close() }
        try await page.loaded()
        let intact = try await page.check("""
            const table = document.querySelector('table');
            return !table.querySelector('[data-label]') && table.rows[2].cells[0].colSpan === 2 &&
                getComputedStyle(table.rows[1].cells[0]).display === 'table-cell';
            """)
        XCTAssertTrue(intact)
    }

    @MainActor
    func testStatementKeepsHeadingsWithValuesAtPhoneWidths() async throws {
        let page = Page("""
            <table><tr><th>Item</th><th>Qty</th><th>Unit price</th><th>Total</th></tr>
              <tr><td>Linen notebook</td><td>2</td><td>USD 16.00</td><td>USD 32.00</td></tr></table>
            """)
        defer { page.close() }
        try await page.loaded()
        let compact = try await page.check("""
            const cells = document.querySelectorAll('tr.line td');
            return cells.length === 4 && getComputedStyle(cells[0]).display === 'grid' &&
                cells[3].dataset.label === 'Total' && cells[3].textContent === 'USD 32.00' &&
                cells[3].offsetTop > cells[0].offsetTop && document.body.scrollWidth <= innerWidth;
            """)
        XCTAssertTrue(compact)
        page.window.setContentSize(NSSize(width: 730, height: 80))
        try await page.wait {
            try await page.check("""
                const cells = document.querySelectorAll('tr.line td');
                return getComputedStyle(cells[0]).display === 'table-cell' && cells[0].offsetTop === cells[3].offsetTop;
                """)
        }
    }

    @MainActor
    func testRegionalPricesStayOnOneLineBesideLongItems() async throws {
        let page = Page("""
            <table><tr><td>Archival linen notebook with a refillable cover and pen loop</td><td>CA$32.00</td></tr>
              <tr><td>Pen case</td><td>R$ 45,00</td></tr>
              <tr><td>Stationery</td><td>149,00 zł</td></tr>
              <tr><td>Refills</td><td>149,00 kr</td></tr></table>
            <table><tr><td>Archival stationery</td><td>100</td><td>CA$120.00</td></tr></table>
            """)
        defer { page.close() }
        page.controller.update(pictures: [], dark: true, pointSize: 24)
        try await page.loaded()
        let singleLine = try await page.check("""
            const main = document.querySelector('main');
            return main.scrollWidth <= main.clientWidth && [...main.querySelectorAll('td:not(:first-child)')].every(cell => {
                const range = document.createRange();
                range.selectNodeContents(cell.querySelector('span') || cell);
                return range.getClientRects().length === 1;
            });
            """)
        XCTAssertTrue(singleLine)
    }

    @MainActor
    func testShortReceiptHeadingsStayTogetherAtLargeType() async throws {
        let page = Page("""
            <table><tr><th>Item</th><th style="text-align:right">Amount</th></tr>
              <tr><td>Linen notebook with a dot grid, refillable cover and pen loop</td>
              <td style="text-align:right">$32.00</td></tr>
            </table>
            """)
        defer { page.close() }
        page.window.setContentSize(NSSize(width: 320, height: 64))
        page.controller.update(pictures: [], dark: true, pointSize: 24)
        try await page.loaded()
        let intact = try await page.check("""
            const main = document.querySelector('main');
            return main.scrollWidth <= main.clientWidth &&
                [...main.querySelectorAll('th, td:last-child')].every(cell => {
                    const range = new Range();
                    range.selectNodeContents(cell.querySelector('span') || cell);
                    return range.getClientRects().length === 1;
                });
            """)
        XCTAssertTrue(intact)
    }

    @MainActor
    func testBlockedAndRevokedPicturesLeaveOnlyReadableLabels() async throws {
        let page = Page(#"""
            <img src="spoke-image://local/0" width="600" height="400">
            <img src="spoke-image://local/1" width="600" height="400" alt=" ">
            <img src="spoke-image://local/2" width="24" height="12" alt="Paper Shop pickup instructions">
            """#)
        defer { page.close() }
        try await page.loaded()
        let compact = page.height
        XCTAssertLessThan(compact, 160)
        for load in [false, true] {
            if load {
                page.controller.update(pictures: try [picture(600, height: 400, index: 0)], dark: false, pointSize: 16)
                try await page.wait { page.height > compact + 150 }
                page.controller.update(pictures: [], dark: false, pointSize: 16)
                try await page.wait { page.height == compact }
            }
            let readable = try await page.check("""
                const [first, second, last] = document.querySelectorAll('.picture');
                const label = last.firstElementChild;
                return !document.images.length && !first.offsetHeight && !second.offsetHeight &&
                    label.innerText === 'Paper Shop pickup instructions' && label.clientWidth >= 80 &&
                    label.clientHeight > 20 && label.scrollWidth <= label.clientWidth && label.scrollHeight <= label.clientHeight;
                """)
            XCTAssertTrue(readable)
        }
        XCTAssertEqual(page.failures, 0)
    }

    @MainActor
    func testTransparentLetteringStaysVisibleAcrossAppearanceChangesWithoutReloading() async throws {
        let page = Page(#"""
            <h2>Ticket</h2>
            <div><img src="spoke-image://local/0" width="200" height="200" alt="Bookshop"></div>
            <div><img src="spoke-image://local/1" width="200" height="200" alt="Pickup"></div>
            <div><img src="spoke-image://local/2" width="80" alt="Stamp"></div>
            """#)
        defer { page.close() }
        try await page.loaded()
        page.controller.update(pictures: [], dark: true, pointSize: 16)
        try await page.wait { try await page.check("return document.documentElement.classList.contains('dark')") }
        let blocked = try await page.check("""
            getSelection().selectAllChildren(document.querySelector('h2'));
            return !document.images.length && document.body.innerText.includes('Bookshop');
            """)
        XCTAssertTrue(blocked)
        XCTAssertEqual(page.controller.imageRequestCount, 0)

        func label(_ width: Int, _ height: Int, tone: CGFloat) throws -> Data {
            let ctx = try XCTUnwrap(CGContext(data: nil, width: width, height: height, bitsPerComponent: 8,
                bytesPerRow: width * 4, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
            ctx.setFillColor(red: tone, green: tone, blue: tone, alpha: 1)
            ctx.fill(CGRect(x: width / 5, y: height / 4, width: width * 3 / 5, height: height / 2))
            return try XCTUnwrap(NSBitmapImageRep(cgImage: XCTUnwrap(ctx.makeImage())).representation(using: .png, properties: [:]))
        }
        let bytes = try [label(400, 100, tone: 0), label(100, 400, tone: 1), label(160, 48, tone: 0)]
        var pictures = [ReaderPicture]()
        _ = await ReaderPictureBatch.load([0, 1, 2], pixels: 120_000, isCurrent: { true }, fetch: { bytes[$0] }) { i, result in
            guard case .ready(let image, let backdrop) = result else { return XCTFail("Expected a decoded label") }
            pictures.append(ReaderPicture(index: i, item: .init(offset: 0, alt: "Ticket", remote: true),
                                          bitmap: image, backdrop: backdrop))
        }
        page.controller.update(pictures: pictures, dark: true, pointSize: 16)
        try await page.wait {
            try await page.check("""
                if (document.images.length !== 3 || [...document.images].some(i => !i.naturalWidth || i.hidden)) return false;
                window.labels = [...document.images].map(img => ({img, src:img.src}));
                return true;
                """)
        }
        for (width, dark) in [(285, true), (160, false), (160, true), (285, false)] {
            page.window.setContentSize(NSSize(width: CGFloat(width), height: 64))
            page.controller.update(pictures: pictures, dark: dark, pointSize: 16)
            try await page.wait {
                try await page.check("""
                    return innerWidth === \(width) && document.documentElement.classList.contains('dark') === \(dark);
                    """)
            }
            let fitted = try await page.check("""
                const side = Math.min(innerWidth, 200);
                const sizes = ['100% 25%', '25% 100%', '100% 100%'];
                const dark = \(dark);
                const ink = dark ? 'rgb(244, 244, 245)' : 'rgb(32, 33, 37)';
                return getSelection().toString() === 'Ticket' && window.labels.every(({img, src}, i) => {
                    const style = getComputedStyle(img);
                    if (document.images[i] !== img || img.src !== src || img.hidden ||
                        img.offsetWidth !== (i === 2 ? 80 : side) || img.offsetHeight !== (i === 2 ? 24 : side) ||
                        style.objectFit !== 'contain' || style.backgroundColor !== 'rgba(0, 0, 0, 0)') return false;
                    const needsBackdrop = i === 1 ? !dark : dark;
                    if (!needsBackdrop) return style.backgroundImage === 'none';
                    return style.backgroundImage.startsWith('linear-gradient(') && style.backgroundImage.includes(ink) &&
                        style.backgroundSize === sizes[i] && style.backgroundPosition === '50% 50%' &&
                        style.backgroundRepeat === 'no-repeat';
                });
                """)
            XCTAssertTrue(fitted, "width \(width), dark \(dark)")
            XCTAssertEqual(page.controller.imageRequestCount, 3)
        }
        page.controller.update(pictures: [], dark: false, pointSize: 16)
        try await page.wait { try await page.check("return !document.images.length && document.body.innerText.includes('Bookshop')") }
        XCTAssertEqual(page.controller.imageRequestCount, 3)
        XCTAssertEqual(page.failures, 0)
    }

    @MainActor
    func testDecodedPicturesReplaceAndRevokeWithoutLosingSelection() async throws {
        let page = Page(receipt)
        defer { page.close() }
        try await page.loaded()
        let height = page.height
        let pending = try await page.check("""
            getSelection().selectAllChildren(document.querySelector('h2'));
            return !document.images.length && document.querySelector('.picture').innerText === 'Notebook';
            """)
        XCTAssertTrue(pending)
        for width in [40, 80] {
            page.controller.update(pictures: try [picture(16, index: 0), picture(width)], dark: false, pointSize: 16)
            try await page.wait {
                try await page.check("""
                    const img = document.images[0];
                    return document.images.length === 1 && !img.hidden && img.naturalWidth === \(width)
                        && img.src.startsWith('spoke-image://local/') && img.alt === 'Notebook';
                    """)
            }
            XCTAssertEqual(page.height, height)
        }
        page.controller.update(pictures: [], dark: false, pointSize: 16)
        try await page.wait {
            try await page.check("""
                return !document.images.length && document.querySelector('.picture').innerText === 'Notebook'
                    && getSelection().toString() === 'Paper Shop';
                """)
        }
        XCTAssertEqual(page.height, height)
        XCTAssertEqual(page.failures, 0)
    }

    @MainActor
    func testRepeatedArtworkSharesOneLocalResourceUntilRevocation() async throws {
        let page = Page(#"""
            <a data-spoke-link="4"><img src="spoke-image://local/0" alt="Cover"></a>
            <a data-spoke-link="9"><img src="spoke-image://local/1" alt="Refill"></a>
            """#, links: [4, 9])
        defer { page.close() }
        try await page.loaded()
        let first = try picture(80, index: 0)
        let copy = ReaderPicture(index: 1, item: first.item, bitmap: first.bitmap, backdrop: first.backdrop)
        func display(_ left: ReaderPicture) async throws -> [String] {
            page.controller.update(pictures: [left, copy], dark: false, pointSize: 16)
            try await page.wait {
                try await page.check("""
                    const [a, b] = document.images;
                    return a?.naturalWidth === \(left.bitmap.width) && b?.naturalWidth === 80;
                    """)
            }
            let urls = try await page.view.callAsyncJavaScript(
                "return Array.from(document.images, img => img.src)", contentWorld: .defaultClient)
            return try XCTUnwrap(urls as? [String])
        }
        let shared = try await display(first)
        XCTAssertEqual(Set(shared).count, 1)
        XCTAssertEqual(page.controller.imageRequestCount, 1)
        let distinct = try await page.check("""
            const [a, b] = document.images;
            return a.alt === 'Cover' && b.alt === 'Refill' && a.closest('[role=link]')
                && b.closest('[role=link]') && a.closest('[role=link]') !== b.closest('[role=link]');
            """)
        XCTAssertTrue(distinct)
        let changed = try await display(picture(100, index: 0))
        XCTAssertEqual(Set(changed).count, 2)
        XCTAssertEqual(changed.last, shared.last)
        XCTAssertEqual(page.controller.imageRequestCount, 2)
        page.controller.update(pictures: [], dark: false, pointSize: 16)
        try await page.wait { try await page.check("return !document.images.length") }
        let restored = try await display(first)
        XCTAssertEqual(Set(restored).count, 1)
        XCTAssertTrue(Set(restored).isDisjoint(with: shared))
        XCTAssertEqual(page.controller.imageRequestCount, 3)
        XCTAssertEqual(page.failures, 0)
    }

    @MainActor
    func testOnlyValidatedLinkSlotsCanAskTheNativeReaderToReview() async throws {
        let page = Page(#"""
            <a data-spoke-link="9"><strong>Review invoice</strong><img src="spoke-image://local/3" alt="Notebook"></a>
            <a data-spoke-link="0">Unavailable</a>
            """#, links: [9])
        defer { page.close() }
        var reviewed: [Int] = []
        page.controller.onLink = { reviewed.append($0) }
        try await page.loaded()
        let inert = try await page.check("""
            const labels = document.querySelectorAll('[role=link]');
            labels[0].click();
            return labels.length === 1 && labels[0].tabIndex === 0
                && labels[0].querySelector('strong')?.innerText === 'Review invoice'
                && labels[0].querySelector('.picture') !== null
                && document.querySelector('main').innerText.includes('Unavailable')
                && !document.querySelector('a, [href], [data-spoke-link]');
            """)
        XCTAssertTrue(inert)
        // Exercise the isolated app message handler separately from a DOM click.
        let sent = try await page.check("""
            for (const value of ['link:0','link:09','link:99','link:9']) {
              window.webkit.messageHandlers.letter.postMessage(value);
            }
            return true;
            """)
        XCTAssertTrue(sent)
        try await page.wait { !reviewed.isEmpty }
        XCTAssertEqual(reviewed, [9])
        XCTAssertEqual(page.view.url?.absoluteString, "about:blank")
    }

    @MainActor
    func testShellDisablesPageScriptsPreviewsResourcesAndNavigation() async throws {
        let page = Page(#"""
            <p onclick="document.title='bad'" style="background-image:url('data:image/png,blocked')">Receipt</p>
            """#)
        defer { page.close() }
        try await page.loaded()
        let config = page.view.configuration
        XCTAssertFalse(config.websiteDataStore.isPersistent)
        XCTAssertFalse(config.defaultWebpagePreferences.allowsContentJavaScript)
        XCTAssertFalse(config.preferences.javaScriptCanOpenWindowsAutomatically)
        XCTAssertFalse(page.view.allowsLinkPreview)
        XCTAssertFalse(page.view.canBecomeKeyView)
        XCTAssertTrue(FormattedMail.ownsFocus(page.view))
        let inert = try await page.check("""
            const p = document.querySelector('p');
            const csp = document.querySelector('meta[http-equiv="Content-Security-Policy"]').content;
            return !p.hasAttribute('onclick') && getComputedStyle(p).backgroundImage === 'none'
                && !document.querySelector('a,form,script,iframe,link,img')
                && csp.includes("default-src 'none'") && csp.includes("img-src spoke-image:")
                && csp.includes("form-action 'none'") && csp.includes("script-src 'none'");
            """)
        XCTAssertTrue(inert)
        let blocked = try await page.check("""
            return await new Promise(resolve => {
              const test = new Image();
              test.onload = () => resolve(false);
              test.onerror = () => resolve(true);
              test.src = 'data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==';
            });
            """)
        XCTAssertTrue(blocked)
        let url = try XCTUnwrap(URL(string: "data:text/html,unapproved"))
        page.view.load(URLRequest(url: url))
        try await page.wait { !page.view.isLoading }
        let original = try await page.check("return document.querySelector('main')?.innerText === 'Receipt';")
        XCTAssertTrue(original)
        XCTAssertEqual(page.failures, 0)
    }

    @MainActor
    func testUnexpectedElementsOversizedLettersAndProcessExitFailOnce() async throws {
        for fragment in [#"<a href="about:blank">Receipt</a>"#, "<form><input></form>",
                         #"<img src="data:image/png,unexpected">"#,
                         String(repeating: #"<img src="spoke-image://local/0">"#, count: 2),
                         String(repeating: "x", count: LetterController.maxBytes + 1),
                         String(repeating: "<p>Receipt</p>", count: 1800)] {
            let page = Page(fragment)
            defer { page.close() }
            try await page.wait { page.failures > 0 || page.height > 0 }
            XCTAssertEqual(page.failures, 1)
            XCTAssertEqual(page.height, 0)
        }
        let page = Page(receipt)
        defer { page.close() }
        try await page.loaded()
        page.height = 0
        page.controller.webViewWebContentProcessDidTerminate(page.view)
        try await page.loaded()
        XCTAssertEqual(page.failures, 0)
        page.controller.webViewWebContentProcessDidTerminate(page.view)
        XCTAssertEqual(page.failures, 1)
    }
}
