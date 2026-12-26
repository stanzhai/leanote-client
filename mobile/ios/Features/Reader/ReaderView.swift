import SwiftUI

/// 阅读屏：push 进入；顶部常驻的返回圆钮 + 标题胶囊 + 分享圆钮，内容从其下滚过。
/// 返回钮用系统自带的（iOS 26 即玻璃圆钮，边缘右滑返回照常生效）；系统导航栏保留但透明。
/// 正文渲染（Textual、公式、图片、链接）在 issue 04；滚动水波在 issue 05。
struct ReaderView: View {
    let noteId: String

    @Environment(AppModel.self) private var model
    @Environment(Prefs.self) private var prefs
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var note: Store.FullNote?
    @State private var markdown = ""
    @State private var ripple = RippleEnvelope()

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                Text(note?.meta.title.isEmpty == false ? note!.meta.title : String(localized: "无标题"))
                    .font(.largeTitle.bold())
                NoteBodyView(markdown: markdown, selectable: !rippleActive)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 20)
            .padding(.top, 8)
            .padding(.bottom, 40)
            .onScrollGeometryChange(for: CGFloat.self) { $0.contentOffset.y } action: { old, new in
                // 模拟器跑不了 Metal 拼接 shader（开了就是一片空白），水波只在真机启用
                #if !targetEnvironment(simulator)
                guard prefs.scrollRipple, !reduceMotion else { return }
                ripple.scrollDelta(new - old)
                #endif
            }
        }
        // 水波暂不挂到阅读屏：挂着 visualEffect 就整屏空白（原因见 RippleLabView），等真机诊断结论再接回
        // .modifier(ScrollRippleEffect(amplitude: ripple.amplitude))
        .scrollEdgeEffectStyle(.soft, for: .top)
        .navigationBarTitleDisplayMode(.inline)
        .toolbarBackground(.hidden, for: .navigationBar)
        .toolbar {
            ToolbarItem(placement: .principal) {
                GlassCapsule {
                    Text("\(note?.notebookTitle ?? "") · \(updatedText)")
                        .font(.footnote.weight(.medium))
                        .lineLimit(1)
                }
                .frame(maxWidth: 240)
            }
            ToolbarItem(placement: .topBarTrailing) {
                // 玻璃由 toolbar 提供，不自叠一层
                ShareLink(item: note?.content ?? "") {
                    Label("分享", systemImage: "square.and.arrow.up")
                }
            }
        }
        .task {
            guard let loaded = try? model.store?.fullNote(id: noteId) else { return }
            note = loaded
            // 富文本先转 Markdown 再走同一管线（spec「阅读屏」）
            if loaded.meta.isMarkdown {
                markdown = Self.withoutDuplicateTitle(loaded.content, title: loaded.meta.title)
            } else {
                markdown = (try? await RichText.toMarkdown(html: loaded.content)) ?? loaded.content
            }
        }
    }

    private var rippleActive: Bool { ripple.amplitude >= 0.3 }

    /// Leanote 笔记常以与标题相同的 `# 一级标题` 开头；大标题已经单独显示，正文里再去掉这一行。
    static func withoutDuplicateTitle(_ markdown: String, title: String) -> String {
        let trimmed = markdown.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !title.isEmpty else { return markdown }
        for heading in ["# ", "#\u{00A0}"] {
            if trimmed.hasPrefix(heading) {
                let rest = trimmed.dropFirst(heading.count)
                let line = rest.prefix { $0 != "\n" }.trimmingCharacters(in: .whitespaces)
                if line == title { return String(rest.drop { $0 != "\n" }).dropFirst().description }
            }
        }
        return markdown
    }

    private var updatedText: String {
        guard let updated = note?.meta.updatedTime else { return "" }
        return Date(timeIntervalSince1970: TimeInterval(updated) / 1000).formatted(.relative(presentation: .named))
    }
}
