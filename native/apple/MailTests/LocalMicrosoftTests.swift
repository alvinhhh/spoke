#if os(macOS)
import XCTest
@testable import Spoke

@MainActor
final class LocalMicrosoftTests: XCTestCase {
    private let client = "11111111-2222-4333-8444-555555555555"
    private let redirect = "msauth.org.spoke.mail.mac://auth"

    func testBrowserOnlyReceivesTheExpectedMicrosoftRequest() throws {
        let page = "https://login.microsoftonline.com/common/oauth2/v2.0/authorize?client_id=\(client)" +
            "&redirect_uri=msauth.org.spoke.mail.mac%3A%2F%2Fauth&response_type=code" +
            "&code_challenge_method=S256&code_challenge=abc&state=once%2Bonly"
        func state(_ text: String) throws -> String? {
            LocalMicrosoft.state(in: try XCTUnwrap(URL(string: text)), clientId: client)
        }
        XCTAssertEqual(try state(page), "once+only")
        for (key, value) in [("https:", "http:"), ("online.com", "online.com.example.org"),
                             ("/common", "/other"), (client, UUID().uuidString), ("mail.mac", "mail"),
                             ("=code&", "=token&"), ("S256", "plain"), ("=abc", "="),
                             ("state=once", "state=&state=once"), ("state=once", "a=once")] {
            XCTAssertNil(try state(page.replacingOccurrences(of: key, with: value)))
        }
    }

    func testOnlyOneResultCanAnswerThisBrowserSession() throws {
        func valid(_ url: String) throws -> Bool {
            LocalMicrosoft.accepts(try XCTUnwrap(URL(string: url)), state: "match")
        }
        XCTAssertTrue(try valid(redirect + "?state=match&code=accepted"))
        XCTAssertTrue(try valid(redirect + "/?error=access_denied&state=match#"))
        for path in [":8080", "/test", ".example.org", "@other"] {
            XCTAssertFalse(try valid(redirect + path + "?state=match&code=c"))
        }
        for query in ["code=c", "code=c&state=other", "state=match", "state=match&code=",
                      "state=match&code=c&%73tate=match", "state=match&code=c&code=c",
                      "state=match&code=c&error=denied", "state=match&code=c#unrelated"] {
            XCTAssertFalse(try valid(redirect + "?" + query))
        }
    }

    func testAccountCacheAndExpiryAreRequired() throws {
        func response(_ cache: Data? = Data([42]), expiry: Int64 = 4_000_000_000) -> LocalMicrosoft.Response {
            .init(url: nil, error: nil, accessToken: "token", subject: "one", expiresAt: expiry, cache: cache)
        }
        XCTAssertEqual(try response().token(for: "one").credential, Data([42]))
        XCTAssertThrowsError(try response().token(for: "two")) { XCTAssertEqual($0 as? NativeIdentityError, .wrongAccount) }
        XCTAssertThrowsError(try response(nil).token(for: "one"))
        XCTAssertThrowsError(try response(Data()).token(for: nil))
        XCTAssertThrowsError(try response(expiry: 0).token(for: nil))
        XCTAssertThrowsError(try JSONDecoder().decode(LocalMicrosoft.Response.self, from: Data(#"{"url":"https://example.org"}"#.utf8)).token(for: "one"))
    }

    func testHelperFailureCodesAreBounded() {
        for (code, expected): (String, NativeIdentityError) in [
            ("offline", .offline), ("denied", .missingConsent), ("wrongAccount", .wrongAccount),
            ("signInTimeout", .signInTimeout), ("registration", .configuration), ("unauthorized", .interactionRequired),
            ("cancelled", .cancelled), ("rateLimited", .rateLimited), ("some other text", .unavailable)
        ] {
            let answer = LocalMicrosoft.Response(url: nil, error: code, accessToken: nil, subject: nil, expiresAt: nil, cache: nil)
            XCTAssertThrowsError(try answer.token(for: nil)) { XCTAssertEqual($0 as? NativeIdentityError, expected) }
        }
    }

    func testNoCredentialsInDescriptions() {
        let request = LocalMicrosoft.Request(clientId: client, hint: "private", subject: nil, cache: nil, forceRefresh: false)
        let response = LocalMicrosoft.Response(url: nil, error: nil, accessToken: "private", subject: "one",
                                               expiresAt: 4_000_000_000, cache: Data([42]))
        for message: any LocalSignInMessage in [request, response] {
            XCTAssertFalse(String(reflecting: message).contains("private"))
            XCTAssertTrue(Mirror(reflecting: message).children.isEmpty)
        }
    }

    func testMissingOrBrokenLocalHelperIsAConfigurationFailure() async throws {
        let missing = SignInChannel(executable: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString))
        defer { missing.close() }
        try await withHelper("read -r request\nexit 1") { broken in
            for helper in [missing, broken] {
                do { _ = try await helper.exchange(["request": "hello"]); XCTFail("Expected a missing response") }
                catch { XCTAssertEqual(error as? NativeIdentityError, .configuration) }
            }
        }
    }

    private func withHelper(_ script: String, check: (SignInChannel) async throws -> Void) async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        defer { try? FileManager.default.removeItem(at: dir) }
        let url = dir.appendingPathComponent("fixture")
        try Data(("#!/bin/sh\n" + script + "\n").utf8).write(to: url)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: url.path)
        let channel = SignInChannel(executable: url)
        defer { channel.close() }
        try await check(channel)
    }

    func testTwoExchangesUseOneProcessAndNoArguments() async throws {
        try await withHelper(#"""
        test "$#" = 0 || exit 1
        read -r request || exit 1
        printf '%s\n' '{"url":"https://example.org/start"}'
        read -r answer || exit 1
        test "$answer" = '{"callback":"ok"}' || exit 1
        printf '%s\n' '{"accessToken":"token","subject":"one","expiresAt":4000000000,"cache":"Kg=="}'
        """#) { channel in
            let page = try await channel.exchange(LocalMicrosoft.Request(clientId: client, hint: nil, subject: nil, cache: nil, forceRefresh: false))
            XCTAssertEqual(page.url?.path, "/start")
            let result = try await channel.exchange(["callback": "ok"])
            XCTAssertEqual(try result.token(for: "one").credential, Data([42]))
        }
    }

    func testTruncatedExtraAndOversizedLinesAreRejected() async throws {
        for response in [
            #"printf '{}'"#, #"printf '{}\n{}\n'"#, #"printf '%1048576s\n' '{}'"#,
            #"printf '{"error":"unauthorized"}\n'; /bin/sleep 0.05; printf '{}\n'"#,
            #"printf '{"url":"https://example.com","error":"offline"}\n'"#
        ] {
            try await withHelper("read -r request\n" + response) { channel in
                do {
                    _ = try await channel.exchange(["request": "ok"])
                    XCTFail("Expected a protocol error")
                } catch { XCTAssertEqual(error as? NativeIdentityError, .unavailable) }
            }
        }
    }

    func testClosingChannelUnblocksAReadAndPreventsFurtherRequests() async throws {
        try await withHelper("read -r request\nread -r more") { channel in
            let pending = Task { try await channel.exchange(["request": "ok"]) }
            try await Task.sleep(for: .milliseconds(100))
            channel.close()
            channel.close()
            do { _ = try await pending.value; XCTFail("Expected a cancellation") }
            catch { XCTAssertEqual(error as? NativeIdentityError, .cancelled) }
            do { _ = try await channel.exchange(["request": "again"]); XCTFail("Expected a closed channel") }
            catch { XCTAssertEqual(error as? NativeIdentityError, .cancelled) }
        }
    }
}
#endif
