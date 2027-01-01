import XCTest
@testable import Spoke

final class MessageOriginTests: XCTestCase {
    private func decode(_ extra: String = "") throws -> MailMessage {
        try JSONDecoder().decode(MailMessage.self, from: Data("""
        {"id":"m","accountId":"work","threadId":"t","internetId":"","inReplyTo":"","references":[],
         "from":"maya@example.test","senderName":"Maya","subject":"Proofs","body":"Text","revision":"1",
         "to":[],"cc":[],"at":1,"attachments":[],"labels":[],"unread":false,"starred":false,"folder":"inbox"\(extra)}
        """.utf8))
    }

    func testEachKnownAppHasAPlainLabel() throws {
        for (wire, name) in [
            ("claude", "Claude"), ("chatGpt", "ChatGPT"), ("codex", "Codex"),
            ("appleMail", "Apple Mail"), ("outlook", "Outlook"), ("thunderbird", "Thunderbird"),
        ] {
            XCTAssertEqual(try decode(#","sentWith":"\#(wire)""#).originLabels, ["Reported mail app · " + name])
        }
    }

    func testAppAndAutomaticMailAreIndependent() throws {
        XCTAssertEqual(try decode(#","autoSubmitted":true"#).originLabels, ["Automated message"])
        XCTAssertEqual(try decode(#","sentWith":"claude","autoSubmitted":false"#).originLabels,
                       ["Reported mail app · Claude"])
        XCTAssertEqual(try decode(#","sentWith":"claude","autoSubmitted":true"#).originLabels,
                       ["Reported mail app · Claude", "Automated message"])
    }

    func testMissingAndUnknownAppsStaySilentAndReadable() throws {
        XCTAssertEqual(try decode().originLabels, [])
        for value in [#""Claude""#, #""unknown""#, #""SomeMailer/1.0""#, "\"\"", "null", "7"] {
            let message = try decode(#","sentWith":\#(value)"#)
            XCTAssertEqual(message.body, "Text")
            XCTAssertEqual(message.originLabels, [], value)
            XCTAssertEqual(try decode(#","sentWith":\#(value),"autoSubmitted":true"#).originLabels, ["Automated message"])
        }
    }
}
