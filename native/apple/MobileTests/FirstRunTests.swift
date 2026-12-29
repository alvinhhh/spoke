#if os(iOS)
import SwiftUI
import XCTest
@testable import Spoke

/// Drives the first-run form with an empty mailbox store and no provider sign-in.
/// Return and Escape run the same Continue and Back shortcuts as a hardware keyboard.
@MainActor
final class FirstRunTests: XCTestCase {
    @MainActor
    private final class Form {
        let mail: Workspace
        private let host: UIViewController
        private let size: CGSize

        init(_ mail: Workspace, host: UIViewController, size: CGSize) {
            self.mail = mail
            self.host = host
            self.size = size
        }

        /// Editable fields from top to bottom.
        var fields: [UITextField] {
            func collect(_ view: UIView) -> [UITextField] {
                if let field = view as? UITextField { return [field] }
                return view.subviews.flatMap { collect($0) }
            }
            return collect(host.view).sorted { top($0) < top($1) }
        }

        var email: UITextField? { fields.count == 1 && !fields[0].isSecureTextEntry ? fields[0] : nil }
        var password: UITextField? { fields.count == 1 && fields[0].isSecureTextEntry ? fields[0] : nil }
        var contentHeight: CGFloat { scroll?.contentSize.height ?? 0 }

        private var scroll: UIScrollView? {
            func find(_ view: UIView) -> UIScrollView? {
                if let scroll = view as? UIScrollView { return scroll }
                if view is UITextField { return nil }
                for subview in view.subviews {
                    if let scroll = find(subview) { return scroll }
                }
                return nil
            }
            return find(host.view)
        }

        private func top(_ view: UIView) -> CGFloat { view.convert(view.bounds, to: host.view).minY }

        func until(_ step: String, file: StaticString = #filePath, line: UInt = #line,
                   _ condition: @MainActor () -> Bool) async throws {
            let deadline = ContinuousClock.now.advanced(by: .seconds(15))
            while true {
                host.view.layoutIfNeeded()
                if condition() { return }
                guard ContinuousClock.now < deadline else {
                    XCTFail("Timed out waiting for \(step)", file: file, line: line)
                    throw MailFailure(code: "timeout")
                }
                try await Task.sleep(for: .milliseconds(2))
            }
        }

        /// A scroll view can report the previous page's height until layout settles.
        func settledHeight(file: StaticString = #filePath, line: UInt = #line) async throws -> CGFloat {
            var height = contentHeight
            var since = ContinuousClock.now
            try await until("a stable page height", file: file, line: line) {
                if abs(contentHeight - height) > 0.5 {
                    height = contentHeight
                    since = .now
                }
                return height > 0 && since.duration(to: .now) > .milliseconds(150)
            }
            return height
        }

        func enter(_ value: String, in field: UITextField, file: StaticString = #filePath, line: UInt = #line) {
            field.becomeFirstResponder()
            field.text = value
            field.sendActions(for: .editingChanged)
            host.view.layoutIfNeeded()
            XCTAssertEqual(field.text, value, "The form rejected the entry", file: file, line: line)
        }

        func goOn(file: StaticString = #filePath, line: UInt = #line) async throws {
            try await press(["\r"], "Continue", file: file, line: line)
        }

        func goBack(file: StaticString = #filePath, line: UInt = #line) async throws {
            try await press([UIKeyCommand.inputEscape, "\u{1b}"], "Back", file: file, line: line)
        }

        private func press(_ inputs: [String], _ name: String, file: StaticString, line: UInt) async throws {
            func command() -> UIKeyCommand? {
                host.keyCommands?.first { $0.modifierFlags.isEmpty && inputs.contains($0.input ?? "") }
            }
            try await until("the \(name) shortcut", file: file, line: line) { command() != nil }
            let key = try XCTUnwrap(command(), file: file, line: line)
            let action = try XCTUnwrap(key.action, file: file, line: line)
            let target = host.target(forAction: action, withSender: key)
            XCTAssertTrue(UIApplication.shared.sendAction(action, to: target, from: key, for: nil),
                          "\(name) was not handled", file: file, line: line)
        }

        /// Every field stays inside the page margins and can be scrolled into view.
        func assertFits(_ step: String, file: StaticString = #filePath, line: UInt = #line) throws {
            host.view.layoutIfNeeded()
            let page = try XCTUnwrap(scroll, file: file, line: line)
            XCTAssertLessThanOrEqual(page.contentSize.width, size.width + 1, step, file: file, line: line)
            var previous: CGFloat = 0
            for field in fields {
                let frame = field.convert(field.bounds, to: page)
                XCTAssertGreaterThanOrEqual(frame.minX, 24, step, file: file, line: line)
                XCTAssertLessThanOrEqual(frame.maxX, size.width - 24, step, file: file, line: line)
                XCTAssertGreaterThanOrEqual(frame.width, 120, step, file: file, line: line)
                XCTAssertGreaterThanOrEqual(frame.minY, previous, step, file: file, line: line)
                XCTAssertLessThanOrEqual(frame.maxY, page.contentSize.height, step, file: file, line: line)
                previous = frame.maxY
            }
        }
    }

    private func withForm(offering providers: [MailProvider], size: CGSize, text: DynamicTypeSize = .large,
                          _ test: @MainActor (Form) async throws -> Void) async throws {
        guard MailRun.testHost, !MailRun.usesCredentials else { throw MailFailure(code: "denied") }
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let engine = try await MailEngine.open(directory: directory,
            key: Data(repeating: 47, count: 32).base64EncodedString())
        let mail = Workspace()
        mail.engine = engine
        mail.loading = false

        let routes = ConnectionRoutes { providers.contains($0) }
        let host = UIHostingController(rootView: ConnectionPane(testRoutes: routes)
            .environment(mail).environment(\.dynamicTypeSize, text))
        // Keep the requested size when the simulator shows its software keyboard.
        host.safeAreaRegions = []
        let previous = scene.keyWindow
        let window = UIWindow(windowScene: scene)
        let container = UIViewController()
        window.rootViewController = container
        window.makeKeyAndVisible()
        container.addChild(host)
        container.view.addSubview(host.view)
        host.view.frame = CGRect(origin: .zero, size: size)
        host.didMove(toParent: container)
        defer {
            window.endEditing(true)
            window.isHidden = true
            window.rootViewController = nil
            previous?.makeKey()
        }

        do {
            let form = Form(mail, host: host, size: size)
            try await form.until("the email field") { form.email?.isFirstResponder == true }
            try await test(form)
            XCTAssertFalse(mail.signingIn)
            XCTAssertNil(mail.failure)
            let accounts: [MailAccount] = try await engine.call(.init(op: "accounts"))
            XCTAssertTrue(accounts.isEmpty)
        } catch {
            await engine.shutdown()
            throw error
        }
        await engine.shutdown()
    }

    func testManualSetupFitsAndKeepsOnlyTheRightEntriesAfterGoingBack() async throws {
        let address = "alexandra.northwind-mailbox@research.example"
        let layouts: [(CGSize, DynamicTypeSize)] = [
            (CGSize(width: 375, height: 667), .large),
            (CGSize(width: 320, height: 568), .large),
            (CGSize(width: 320, height: 568), .accessibility3)
        ]
        for (size, text) in layouts {
            try await withForm(offering: [], size: size, text: text) { form in
                let layout = "\(Int(size.width)) points, \(text)"
                try form.assertFits("Email, \(layout)")
                form.enter(address, in: try XCTUnwrap(form.email))
                try await form.goOn()
                try await form.until("empty server fields") {
                    form.fields.count == 2 && form.fields[0].isFirstResponder
                }
                XCTAssertTrue(form.fields.allSatisfy { !$0.isSecureTextEntry && $0.text?.isEmpty != false })
                try form.assertFits("Servers, \(layout)")

                form.enter("imap.research.example", in: form.fields[0])
                form.enter("smtp.research.example", in: form.fields[1])
                try await form.goOn()
                try await form.until("the password field") { form.password?.isFirstResponder == true }
                try form.assertFits("Password, \(layout)")
                form.enter("synthetic-password", in: try XCTUnwrap(form.password))

                // The same address keeps its servers, but never the password.
                try await form.goBack()
                try await form.until("the address after Back") { form.email?.isFirstResponder == true }
                XCTAssertEqual(form.email?.text, address)
                try await form.goOn()
                try await form.until("password entry for the same servers") { form.password?.isFirstResponder == true }
                XCTAssertEqual(form.password?.text ?? "", "")

                // A different address must not inherit either server.
                try await form.goBack()
                try await form.until("the address to change") { form.email?.isFirstResponder == true }
                form.enter("desk@paper.example", in: try XCTUnwrap(form.email))
                try await form.goOn()
                try await form.until("server fields for the new address") {
                    form.fields.count == 2 && form.fields[0].isFirstResponder
                }
                XCTAssertTrue(form.fields.allSatisfy { $0.text?.isEmpty != false })
                try await form.goBack()
                try await form.until("the changed address after Back") { form.email?.isFirstResponder == true }
                XCTAssertEqual(form.email?.text, "desk@paper.example")
            }
        }
    }

    func testRefusedAddressCanBeCorrectedInPlace() async throws {
        // The page is shorter than the form, so its scroll height shows when an error is visible.
        try await withForm(offering: [.graph], size: CGSize(width: 375, height: 200)) { form in
            let height = try await form.settledHeight()
            XCTAssertGreaterThan(height, 200)
            // Gmail is recognized, but this configuration offers only Microsoft.
            for refused in ["incomplete", "ada@gmail.com"] {
                form.enter(refused, in: try XCTUnwrap(form.email))
                try await form.until("the previous error to clear") { abs(form.contentHeight - height) < 1 }
                try await form.goOn()
                try await form.until("the error below \(refused)") { form.contentHeight > height + 20 }
                try await form.until("the address field to be editable") { form.email?.isEnabled == true }
                try await form.until("the cursor to return to the address") { form.email?.isFirstResponder == true }
                XCTAssertEqual(form.email?.text, refused)
            }
            form.enter("ada@icloud.com", in: try XCTUnwrap(form.email))
            try await form.goOn()
            try await form.until("password entry for the corrected address") { form.password?.isFirstResponder == true }
        }
    }

    func testBackFromManualSetupOffersOnlyConfiguredProviders() async throws {
        var heights: [CGFloat] = []
        for providers in [[MailProvider.graph], [.gmail, .graph]] {
            try await withForm(offering: providers, size: CGSize(width: 375, height: 200)) { form in
                form.enter("ada@icloud.com", in: try XCTUnwrap(form.email))
                try await form.goOn()
                try await form.until("the password field") { form.password?.isFirstResponder == true }
                try await form.goBack()
                try await form.until("the sign-in choices") { form.fields.isEmpty }
                heights.append(try await form.settledHeight())
                try await form.goBack()
                try await form.until("the address after the choices") { form.email?.isFirstResponder == true }
                XCTAssertEqual(form.email?.text, "ada@icloud.com")
            }
        }
        // One more provider adds one 46-point button and its 12-point gap.
        XCTAssertEqual(heights[1] - heights[0], 58, accuracy: 6)
    }
}
#endif
