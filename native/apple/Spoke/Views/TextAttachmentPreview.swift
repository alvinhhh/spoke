import Foundation
import SwiftUI

struct TextAttachmentPreview: View {
    @Environment(\.dismiss) private var dismiss
    let filename: String
    let text: String

    private var shortFile: Bool {
        text.utf8.count <= 240 && text.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline).count <= 4
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                Text(verbatim: filename)
                    .font(.headline)
                    .lineLimit(1).truncationMode(.middle)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityAddTraits(.isHeader)
                Button { dismiss() } label: {
                    Text("Close").fixedSize()
                        #if os(iOS)
                        .frame(minWidth: 44, minHeight: 44)
                        #endif
                }
                .keyboardShortcut(.cancelAction)
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 8)
            #if os(iOS)
            .padding(.top, 8)
            #endif
            Divider()
            if text.isEmpty {
                Text("Empty file")
                    .foregroundStyle(MailColor.secondary)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ReadOnlyDocument(text: text, label: "Text of " + filename, monospaced: true)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .foregroundStyle(MailColor.ink)
        .background(MailColor.paper)
        #if os(macOS)
        .frame(minWidth: 420, idealWidth: shortFile ? 480 : 640,
               minHeight: shortFile ? 160 : 300, idealHeight: shortFile ? 200 : 480)
        #else
        .presentationDetents(shortFile ? [.height(230), .large] : [.large])
        .presentationDragIndicator(.visible)
        #endif
    }
}
