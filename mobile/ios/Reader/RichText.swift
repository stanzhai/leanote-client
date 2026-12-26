import Foundation
import Demark

/// 富文本（`IsMarkdown=false`）→ Markdown：Demark 的 html-to-md 引擎跑在 JavaScriptCore 上，无 WebView。
@MainActor
enum RichText {
    private static let converter = Demark()

    static func toMarkdown(html: String) async throws -> String {
        var options = DemarkOptions()
        options.engine = .htmlToMd
        return try await converter.convertToMarkdown(html, options: options)
    }
}
