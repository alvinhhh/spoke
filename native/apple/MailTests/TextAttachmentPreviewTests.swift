import Foundation
import XCTest
@testable import Spoke

final class TextAttachmentPreviewTests: XCTestCase {
    private func message(eligible: Bool? = true) throws -> MailMessage {
        let data = Data(#"""
        {"id":"q2","accountId":"work","threadId":"quote","internetId":"q2@example.test",
         "inReplyTo":"","references":[],"from":"a@example.test","senderName":"Maya","subject":"Quote",
         "body":"Latest","revision":"2","to":[],"cc":[],"at":1,
         "attachments":[{"name":"quote.txt","mime":"text/plain","data":""}],
         "labels":[],"unread":false,"starred":false,"folder":"inbox"}
        """#.utf8)
        var message = try JSONDecoder().decode(MailMessage.self, from: data)
        message.attachmentInfo = [AttachmentInfo(bytes: 23, version: "original", canPreviewText: eligible)]
        return message
    }

    func testPreviewBindsTheSelectedFileAndMailbox() throws {
        let request = try message().attachmentRequest(at: 0, preview: true)
        XCTAssertEqual(request.op, "previewAttachment")
        XCTAssertEqual(request.accountId, "work")
        XCTAssertEqual(request.messageId, "q2")
        XCTAssertEqual(request.index, 0)
        XCTAssertEqual(request.fileVersion, "original")
    }

    func testMissingPermissionDoesNotBlockSaving() throws {
        for allowed in [nil, false] as [Bool?] {
            let m = try message(eligible: allowed)
            XCTAssertThrowsError(try m.attachmentRequest(at: 0, preview: true))
            XCTAssertEqual(try m.attachmentRequest(at: 0).op, "attachment")
        }
    }

    func testStaleAttachmentSlotIsRejected() throws {
        var m = try message()
        XCTAssertThrowsError(try m.attachmentRequest(at: 1, preview: true))
        m.attachmentInfo = []
        XCTAssertThrowsError(try m.attachmentRequest(at: 0, preview: true))
    }

    func testDescriptionDoesNotExposeText() throws {
        let preview = try JSONDecoder().decode(AttachmentPreview.self, from: Data(#"{"text":"private contents"}"#.utf8))
        XCTAssertEqual(preview.text, "private contents")
        XCTAssertFalse(String(describing: preview).contains("private"))
    }
}
