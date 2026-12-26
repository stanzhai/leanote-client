import Testing
import Foundation
@testable import Leanote

/// 渲染前预处理与富文本转换。
struct ReaderTests {
    @Test func taskListBecomesCheckboxGlyphs() {
        #expect(MarkdownPreprocess.taskListLine("- [ ] 真机验证") == "- ☐ 真机验证")
        #expect(MarkdownPreprocess.taskListLine("- [x] 外壳") == "- ☑ 外壳")
        #expect(MarkdownPreprocess.taskListLine("1. [X] 完成") == "1. ☑ 完成")
        #expect(MarkdownPreprocess.taskListLine("- 普通列表") == "- 普通列表")
        #expect(MarkdownPreprocess.apply("- [ ] a\n- [x] b") == "- ☐ a\n- ☑ b")
    }

    @Test func displayMathBecomesAlignedMathFence() {
        #expect(MarkdownPreprocess.apply("$$E=mc^2$$") == "```math\n\\begin{aligned}& E=mc^2\\end{aligned}\n```")
        #expect(MarkdownPreprocess.apply("$$\n\\int_0^1 x^2 dx\n$$\n\n后文") == "```math\n\\begin{aligned}& \\int_0^1 x^2 dx\\end{aligned}\n```\n\n后文")
        #expect(MarkdownPreprocess.apply("行内 $x_i$ 不动") == "行内 $x_i$ 不动")
        // 整段只有一个行内公式的段落也包一层
        #expect(MarkdownPreprocess.apply("$a_i$") == "$\\begin{aligned}& a_i\\end{aligned}$")
        // 已在 aligned 里的不动；没闭合的 $$ 原样保留
        #expect(MarkdownPreprocess.mathBlock("\\begin{aligned} x &= 1\\end{aligned}") == "\\begin{aligned} x &= 1\\end{aligned}")
        #expect(MarkdownPreprocess.apply("前文\n$$\n未闭合") == "前文\n$$\n未闭合")
    }

    @Test func mermaidGetsHintAndCodeFencesAreUntouched() {
        #expect(MarkdownPreprocess.apply("```mermaid\ngraph TD; A-->B\n```") == "> iOS 端暂不渲染 Mermaid 图，以下为源码。\n```mermaid\ngraph TD; A-->B\n```")
        #expect(MarkdownPreprocess.apply("```\n- [ ] 不是任务\n$$ 也不是公式 $$\n```") == "```\n- [ ] 不是任务\n$$ 也不是公式 $$\n```")
    }

    @Test func applyIsIdempotent() {
        let once = MarkdownPreprocess.apply("- [ ] a\n\n$$x$$\n\n$a^2$\n\n```mermaid\nA\n```")
        #expect(MarkdownPreprocess.apply(once) == once)
    }

    @MainActor @Test func richTextConvertsToMarkdown() async throws {
        let md = try await RichText.toMarkdown(html: "<h1>标题</h1><p>a <b>b</b> and <i>i</i></p><ul><li>x</li></ul><pre><code>let a = 1</code></pre>")
        #expect(md.contains("# 标题"))
        #expect(md.contains("**b**"))
        #expect(md.contains("*i*"))
        #expect(md.contains("- x"))
        #expect(md.contains("```\nlet a = 1"))
    }

    @Test func imageURLMapping() throws {
        let leanote = URL(string: "leanote://file/getImage?fileId=abc123")!
        var expected = URLComponents(string: "https://n.io/api/file/getImage")!
        expected.queryItems = [URLQueryItem(name: "token", value: "t"), URLQueryItem(name: "fileId", value: "abc123")]
        #expect(ImageStore.imageURL(for: leanote, host: "https://n.io", token: "t")?.absoluteString == expected.url?.absoluteString)
        #expect(ImageStore.imageURL(for: URL(string: "https://x.io/a.png")!, host: "https://n.io", token: "t")?.absoluteString == "https://x.io/a.png")
        #expect(ImageStore.imageURL(for: URL(string: "file:///etc")!, host: "https://n.io", token: "t") == nil)
    }
}
