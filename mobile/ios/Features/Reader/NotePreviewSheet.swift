import SwiftUI

/// 长按笔记行弹出的底部预览卡（GLOSSARY「玻璃模态」）：系统 sheet，中等高度起，背后列表可见并变暗。
/// 内容：标题、笔记本徽章、日期、正文前约 800 字的渲染结果；按钮「打开」「分享」。
struct NotePreviewSheet: View {
    let noteId: String
    let onOpen: (String) -> Void

    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var note: Store.FullNote?
    @State private var markdown = ""

    /// 预览只渲染前 800 个字符，截断到最近的行。
    private static let previewLimit = 800

    var body: some View {
        Group {
            if let note {
                ScrollView {
                    VStack(alignment: .leading, spacing: 12) {
                        HStack(spacing: 8) {
                            Text(note.notebookTitle).notebookBadge()
                            Text(Date(timeIntervalSince1970: TimeInterval(note.meta.updatedTime) / 1000), format: .relative(presentation: .named))
                                .font(.caption).foregroundStyle(.secondary)
                            Spacer()
                        }
                        Text(note.meta.title.isEmpty ? String(localized: "无标题") : note.meta.title)
                            .font(.title2.bold())
                        NoteBodyView(markdown: markdown)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 20)
                    .padding(.vertical, 12)
                }
                .safeAreaInset(edge: .bottom) {
                    HStack(spacing: 12) {
                        Button {
                            dismiss()
                            onOpen(noteId)
                        } label: {
                            Label("打开", systemImage: "arrow.up.left.and.arrow.down.right")
                                .frame(maxWidth: .infinity)
                        }
                        .buttonStyle(.glassProminent)
                        ShareLink(item: note.content) {
                            Label("分享", systemImage: "square.and.arrow.up")
                                .frame(maxWidth: .infinity)
                        }
                        .buttonStyle(.glass)
                    }
                    .padding(.horizontal, 20)
                    .padding(.bottom, 8)
                }
            } else {
                ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .presentationDetents([.medium, .large])
        .presentationBackgroundInteraction(.enabled(upThrough: .medium))
        .task {
            guard let loaded = try? model.store?.fullNote(id: noteId) else { return }
            note = loaded
            var body = loaded.content
            if loaded.meta.isMarkdown {
                body = ReaderView.withoutDuplicateTitle(body, title: loaded.meta.title)
            } else {
                body = (try? await RichText.toMarkdown(html: body)) ?? body
            }
            markdown = Self.prefix(body, Self.previewLimit)
        }
    }

    /// 截到不超过 `limit` 个字符的最近一行边界；不够就原样。
    static func prefix(_ text: String, _ limit: Int) -> String {
        guard text.count > limit else { return text }
        let head = String(text.prefix(limit))
        if let newline = head.lastIndex(of: "\n"), newline != head.startIndex {
            return String(head[..<newline])
        }
        return head
    }
}
