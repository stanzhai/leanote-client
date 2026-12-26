import SwiftUI
import Textual
import SafariServices

/// 正文渲染：Textual `.gitHub` 预设为底，按 Alma 聊天屏调整——表格圆角描边卡片、代码块圆角卡片 + 语言标签 + 复制。
/// 链接走 SFSafariViewController；图片点击进全屏查看器。
struct NoteBodyView: View {
    let markdown: String
    /// 水波进行中必须关：Textual 的选择层是 UIKit overlay，进不了 shader 滤镜层（会整块空白）。
    var selectable = true
    @Environment(AppModel.self) private var model
    @State private var viewerImage: Image?

    var body: some View {
        StructuredText(markdown: MarkdownPreprocess.apply(markdown), syntaxExtensions: [.math])
            // 自定义块样式要写在外层：离视图更近的 environment 修饰符优先，会被 .gitHub 整体样式盖掉
            .textual.codeBlockStyle(LeanoteCodeBlockStyle())
            .textual.tableStyle(LeanoteTableStyle())
            .textual.structuredTextStyle(.gitHub)
            .modifier(BodySelection(enabled: selectable))
            .textual.imageAttachmentLoader(NoteImageLoader(store: imageStore) { image in
                viewerImage = image
            })
            .environment(\.openURL, OpenURLAction { url in
                openLink(url)
                return .handled
            })
            .sheet(item: Binding(get: { viewerImage.map(ImageViewerState.init) }, set: { _ in viewerImage = nil })) { state in
                ImageViewer(image: state.image)
            }
    }

    private var imageStore: ImageStore {
        ImageStore(host: model.account?.host ?? "", token: (try? model.keychainToken(model.account?.userId ?? "")) ?? "")
    }

    private func openLink(_ url: URL) {
        guard let scene = UIApplication.shared.connectedScenes.first(where: { $0.activationState == .foregroundActive }) as? UIWindowScene,
              let root = scene.keyWindow?.rootViewController else { return }
        var top = root
        while let presented = top.presentedViewController { top = presented }
        top.present(SFSafariViewController(url: url), animated: true)
    }
}

/// 开 / 关两种 `TextSelectability` 是不同类型，条件分支只能放在 ViewModifier 里。
private struct BodySelection: ViewModifier {
    let enabled: Bool

    func body(content: Content) -> some View {
        if enabled {
            content.textual.textSelection(.enabled)
        } else {
            content.textual.textSelection(.disabled)
        }
    }
}

private struct ImageViewerState: Identifiable {
    let id = UUID()
    let image: Image
}

/// 代码块：圆角卡片，左上语言标签，右上复制按钮。
struct LeanoteCodeBlockStyle: StructuredText.CodeBlockStyle {
    func makeBody(configuration: Configuration) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text((configuration.languageHint ?? "code").uppercased())
                    .font(.caption2.monospaced().weight(.semibold))
                    .foregroundStyle(.secondary)
                Spacer()
                Button {
                    configuration.codeBlock.copyToPasteboard()
                } label: {
                    Image(systemName: "doc.on.doc").font(.caption)
                }
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)
                .accessibilityLabel("复制代码")
            }
            .padding(.horizontal, 12)
            .padding(.top, 8)
            configuration.label
                .padding(12)
                .padding(.top, -4)
        }
        .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 14))
        .padding(.vertical, 2)
    }
}

/// 表格：圆角描边卡片。
struct LeanoteTableStyle: StructuredText.TableStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .clipShape(RoundedRectangle(cornerRadius: 12))
            .overlay(RoundedRectangle(cornerRadius: 12).stroke(.separator))
            .padding(.vertical, 4)
    }
}

/// 全屏图片查看器：双指缩放、保存到相册、分享；点空白处关闭。
struct ImageViewer: View {
    let image: Image
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            ZoomableImage(image: image)
                .ignoresSafeArea()
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("完成") { dismiss() }
                    }
                    ToolbarItemGroup(placement: .primaryAction) {
                        if let data = image.pngData() {
                            ShareLink(item: data, preview: SharePreview("image", image: image))
                            Button("保存到相册", systemImage: "square.and.arrow.down") {
                                UIImageWriteToSavedPhotosAlbum(UIImage(data: data) ?? UIImage(), nil, nil, nil)
                            }
                        }
                    }
                }
                .toolbarBackground(.visible, for: .navigationBar)
        }
    }
}

private struct ZoomableImage: UIViewRepresentable {
    let image: Image
    @Environment(\.dismiss) private var dismiss

    func makeUIView(context: Context) -> UIScrollView {
        let scroll = UIScrollView()
        scroll.minimumZoomScale = 1
        scroll.maximumZoomScale = 6
        scroll.showsVerticalScrollIndicator = false
        scroll.showsHorizontalScrollIndicator = false
        scroll.delegate = context.coordinator
        scroll.backgroundColor = .clear
        let imageView = UIImageView(image: UIImage(image))
        imageView.contentMode = .scaleAspectFit
        imageView.frame = UIScreen.main.bounds
        imageView.tag = 1
        scroll.addSubview(imageView)
        let tap = UITapGestureRecognizer(target: context.coordinator, action: #selector(Coordinator.close))
        scroll.addGestureRecognizer(tap)
        return scroll
    }

    func updateUIView(_ scroll: UIScrollView, context: Context) {
        (scroll.viewWithTag(1) as? UIImageView)?.image = UIImage(image)
    }

    func makeCoordinator() -> Coordinator { Coordinator(onClose: { dismiss() }) }

    final class Coordinator: NSObject, UIScrollViewDelegate {
        let onClose: () -> Void
        init(onClose: @escaping () -> Void) { self.onClose = onClose }
        func viewForZooming(in scrollView: UIScrollView) -> UIView? { scrollView.viewWithTag(1) }
        @objc func close() { onClose() }
    }
}

@MainActor
extension Image {
    func pngData() -> Data? {
        let renderer = ImageRenderer(content: self.resizable().scaledToFit())
        return renderer.uiImage?.pngData()
    }
}

@MainActor
extension UIImage {
    convenience init(_ image: Image) {
        let renderer = ImageRenderer(content: image.resizable())
        renderer.scale = 1
        if let cg = renderer.uiImage?.cgImage { self.init(cgImage: cg) } else { self.init() }
    }
}

