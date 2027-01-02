#if os(macOS)
import SwiftUI

/// The bar belongs to the editor. The primary send actions don't move when
/// it opens. Narrow replies keep the same commands in two overflow menus.
struct FormattingBar: View {
    let editor: BodyFormatting
    let picture: () -> Void
    @State private var colors = false
    private var style: DraftFormat { editor.current }

    var body: some View {
        ViewThatFits(in: .horizontal) {
            row(wide: true)
            row(wide: false)
        }
        .font(.system(size: 13))
        .foregroundStyle(MailColor.read)
        .padding(.horizontal, 5).padding(.vertical, 4)
        .background(MailColor.field, in: RoundedRectangle(cornerRadius: 9))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Formatting")
    }

    private func row(wide: Bool) -> some View {
        HStack(spacing: 1) {
            if wide {
                tool("Undo", "arrow.uturn.backward", shortcut: "⌘Z") { editor.view?.undoManager?.undo() }
                tool("Redo", "arrow.uturn.forward", shortcut: "⇧⌘Z") { editor.view?.undoManager?.redo() }
                rule
                Menu {
                    faces
                } label: {
                    HStack(spacing: 4) {
                        Text(style.font?.name ?? "Default").lineLimit(1)
                        Image(systemName: "chevron.down").font(.system(size: 9))
                    }
                    .frame(width: 90, height: 25)
                }
                .menuAppearance("Font")
                menu("Text size", "textformat.size") { sizes }
                rule
            } else {
                menu("Font and size", "textformat.size") {
                    Menu("Font") { faces }
                    Menu("Text size") { sizes }
                }
            }
            tool("Bold", "bold", active: style.contains(.bold), shortcut: "⌘B") { editor.toggle(.bold) }
            tool("Italic", "italic", active: style.contains(.italic), shortcut: "⌘I") { editor.toggle(.italic) }
            tool("Underline", "underline", active: style.contains(.underline), shortcut: "⌘U") { editor.toggle(.underline) }
            if wide {
                tool("Strikethrough", "strikethrough", active: style.contains(.strike), shortcut: "⇧⌘X") { editor.toggle(.strike) }
            }
            tool("Text and highlight colors", "paintpalette", active: style.color != nil || style.highlight != nil) {
                colors.toggle()
            }.popover(isPresented: $colors, arrowEdge: .bottom) {
                FormatColors(editor: editor)
            }
            rule
            if wide {
                menu("Alignment", alignmentSymbol) { alignment }
                tool("Numbered list", "list.number", shortcut: "⇧⌘7") { editor.list(.number) }
                tool("Bulleted list", "list.bullet", shortcut: "⇧⌘8") { editor.list(.bullet) }
                tool("Decrease indent", "decrease.indent", shortcut: "⌘[") { editor.indent(-1) }
                tool("Increase indent", "increase.indent", shortcut: "⌘]") { editor.indent(1) }
                tool("Quote", "text.quote", active: style.contains(.quote), shortcut: "⇧⌘9") { editor.toggle(.quote) }
                rule
            } else {
                menu("Paragraph and more", "text.alignleft") {
                    alignment
                    Divider()
                    Button("Numbered list", systemImage: "list.number") { editor.list(.number) }
                    Button("Bulleted list", systemImage: "list.bullet") { editor.list(.bullet) }
                    Button("Decrease indent", systemImage: "decrease.indent") { editor.indent(-1) }
                    Button("Increase indent", systemImage: "increase.indent") { editor.indent(1) }
                    Button("Quote", systemImage: "text.quote") { editor.toggle(.quote) }
                    Button("Strikethrough", systemImage: "strikethrough") { editor.toggle(.strike) }
                    Divider()
                    Button("Undo", systemImage: "arrow.uturn.backward") { editor.view?.undoManager?.undo() }
                    Button("Redo", systemImage: "arrow.uturn.forward") { editor.view?.undoManager?.redo() }
                }
            }
            tool("Insert link", "link", active: style.link != nil, shortcut: "⌘K") { editor.startLink() }
            tool("Insert photo", "photo", action: picture)
            tool("Emoji", "face.smiling") {
                if let view = editor.view { view.window?.makeFirstResponder(view) }
                NSApp.orderFrontCharacterPalette(nil)
            }
            tool("Clear formatting", "eraser", shortcut: "⌘\\") { editor.change { $0 = DraftFormat() } }
        }
        .fixedSize()
    }

    private var rule: some View {
        Rectangle().fill(MailColor.secondary.opacity(0.28)).frame(width: 1, height: 15).padding(.horizontal, 4)
    }

    private func tool(_ title: String, _ icon: String, active: Bool = false, shortcut: String? = nil,
                      action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: icon)
                .foregroundStyle(active ? MailColor.accent : MailColor.read)
                .frame(width: 26, height: 26)
                .background(active ? MailColor.wash : .clear, in: RoundedRectangle(cornerRadius: 5))
                .contentShape(Rectangle())
        }
        .buttonStyle(ComposerToolStyle())
        .help(shortcut.map { title + "  " + $0 } ?? title)
        .accessibilityLabel(title)
        .accessibilityAddTraits(active ? .isSelected : [])
    }

    private func menu(_ title: String, _ symbol: String, @ViewBuilder items: () -> some View) -> some View {
        Menu(content: items) { Image(systemName: symbol).frame(width: 27, height: 26) }
            .menuAppearance(title)
    }

    private var faces: some View {
        Picker("Font", selection: Binding(get: { style.font }, set: { face in editor.change { $0.font = face } })) {
            Text("Default").tag(DraftFormat.Face?.none)
            ForEach(DraftFormat.Face.allCases, id: \.self) { face in
                Text(face.name).font(.custom(face.name, size: 14)).tag(Optional(face))
            }
        }.pickerStyle(.inline).labelsHidden()
    }

    private var sizes: some View {
        Picker("Text size", selection: Binding(get: { style.size }, set: { size in editor.change { $0.size = size } })) {
            Text("Small").tag(Optional(10))
            Text("Normal").tag(Int?.none)
            Text("Large").tag(Optional(18))
            Text("Huge").tag(Optional(26))
        }.pickerStyle(.inline).labelsHidden()
    }

    private var alignmentSymbol: String {
        switch style.alignment {
        case .center: "text.aligncenter"
        case .right: "text.alignright"
        default: "text.alignleft"
        }
    }

    private var alignment: some View {
        Picker("Alignment", selection: Binding(get: { style.alignment ?? .left },
            set: { alignment in editor.change(paragraph: true) { $0.alignment = alignment } })) {
            Label("Align left", systemImage: "text.alignleft").tag(DraftFormat.Alignment.left)
            Label("Center", systemImage: "text.aligncenter").tag(DraftFormat.Alignment.center)
            Label("Align right", systemImage: "text.alignright").tag(DraftFormat.Alignment.right)
        }.pickerStyle(.inline).labelsHidden()
    }
}

private extension View {
    func menuAppearance(_ title: String) -> some View {
        menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
            .pointerHighlight().help(title).accessibilityLabel(title)
    }
}

private struct FormatColors: View {
    let editor: BodyFormatting
    @Environment(\.dismiss) private var dismiss
    private static let shades = ["Light", "Medium", "Dark"]
    private static let hues = ["gray", "red", "orange", "yellow", "green", "teal", "blue", "purple"]
    private static let colors = [
        0xFFFFFF,0xFFCFCC,0xFFDAB5,0xFFF0A8,0xC5ECC2,0xB6F0E9,0xC7DFFD,0xE1D2FC,
        0x8F939D,0xDC3030,0xEF790E,0xEEBC0F,0x259942,0x009C96,0x1865CE,0x9146E0,
        0x151619,0x8C1717,0x8C4108,0x795907,0x156228,0x00635D,0x163F91,0x55258F
    ]

    var body: some View {
        VStack(alignment: .leading, spacing: 15) {
            palette("Text color", selected: editor.current.color) { rgb in editor.change { $0.color = rgb } }
            palette("Highlight", selected: editor.current.highlight) { rgb in editor.change { $0.highlight = rgb } }
        }.padding(14)
    }

    private func palette(_ title: String, selected: Int?, action: @escaping (Int?) -> Void) -> some View {
        VStack(alignment: .leading, spacing: 7) {
            HStack {
                Text(title).font(.system(size: 12, weight: .medium))
                Spacer()
                Button("Reset") { action(nil); dismiss() }
                    .buttonStyle(.plain).font(.system(size: 12)).foregroundStyle(MailColor.accent)
                    .accessibilityLabel("Reset " + title.lowercased())
            }
            Grid(horizontalSpacing: 5, verticalSpacing: 5) {
                ForEach(0..<3) { row in
                    GridRow {
                        ForEach(0..<8) { column in
                            let code = Self.colors[row * 8 + column]
                            let name = code == 0xffffff ? "White" : code == 0x151619 ? "Black" : Self.shades[row] + " " + Self.hues[column]
                            Button { action(code); dismiss() } label: {
                                RoundedRectangle(cornerRadius: 4).fill(Color(nsColor: BodyTypography.color(code)))
                                    .frame(width: 21, height: 21)
                                    .overlay(RoundedRectangle(cornerRadius: 4).strokeBorder(.primary.opacity(0.16)))
                                    .overlay {
                                        if code == selected {
                                            Image(systemName: "checkmark").font(.caption.bold()).foregroundStyle(row == 0 ? .black : .white)
                                        }
                                    }
                            }
                            .buttonStyle(.plain).accessibilityLabel(name + " " + title.lowercased()).help(name)
                        }
                    }
                }
            }
        }
    }
}

struct ComposerLinkSheet: View {
    let editor: BodyFormatting
    let edit: BodyFormatting.LinkEdit
    @State private var label: String
    @State private var target: String
    @FocusState private var focused: Bool
    @Environment(\.dismiss) private var dismiss

    init(editor: BodyFormatting, edit: BodyFormatting.LinkEdit) {
        self.editor = editor
        self.edit = edit
        _label = State(initialValue: edit.original)
        _target = State(initialValue: edit.target)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(edit.target.isEmpty ? "Insert link" : "Edit link").font(.headline)
            VStack(alignment: .leading, spacing: 6) {
                Text("Text to display").font(.callout)
                TextField("Link text", text: $label).accessibilityLabel("Text to display")
            }
            VStack(alignment: .leading, spacing: 6) {
                Text("Web or email address").font(.callout)
                TextField("https://", text: $target)
                    .accessibilityLabel("Web or email address").focused($focused)
            }
            HStack {
                if !edit.target.isEmpty {
                    Button("Remove link") { complete(nil) }.buttonStyle(.plain)
                }
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Apply") { complete(target) }
                    .disabled(DraftFormat.destination(target) == nil)
                    .keyboardShortcut(.defaultAction)
            }
        }
        .textFieldStyle(.roundedBorder)
        .frame(width: 340).padding(20)
        .onAppear { focused = true }
    }

    private func complete(_ url: String?) {
        if editor.finishLink(edit, label: url == nil ? edit.original : label, destination: url) { dismiss() }
    }
}
#endif
