import Foundation

/// 渲染前对 Markdown 源做的预处理（幂等）。
/// - 任务列表 `- [ ]` / `- [x]` → ☐ / ☑（Textual 0.5.0 不渲染复选框）
/// - `$$…$$` 块 → ```` ```math ```` 代码块，内容包进 `\begin{aligned}& … \end{aligned}`
///   （swiftui-math 0.1.0 把独占一段的公式排错：上/下标掉到行首、整式右移；
///   放进带 `&` 的 aligned 环境后正常，见 issue 04 的探测记录）
/// - 整段只有一个 `$…$` 的段落：同样包一层
/// - ```` ```mermaid ```` → 前面加一行提示（iOS 端不渲染 Mermaid）
enum MarkdownPreprocess {
    static let mermaidHint = "> iOS 端暂不渲染 Mermaid 图，以下为源码。"

    static func apply(_ markdown: String) -> String {
        let lines = markdown.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        var out: [String] = []
        var inFence = false
        var mathBody: [String]? = nil
        for line in lines {
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if trimmed.hasPrefix("```") { inFence.toggle() }
            if inFence {
                if trimmed == "```mermaid", out.last != mermaidHint { out.append(mermaidHint) }
                out.append(line)
                continue
            }
            if let body = mathBody {
                if trimmed == "$$" {
                    out.append("```math")
                    out.append(mathBlock(body.joined(separator: "\n")))
                    out.append("```")
                    mathBody = nil
                } else {
                    mathBody?.append(line)
                }
                continue
            }
            // 单行 $$…$$
            if trimmed.hasPrefix("$$"), trimmed.hasSuffix("$$"), trimmed.count > 4 {
                out.append("```math")
                out.append(mathBlock(String(trimmed.dropFirst(2).dropLast(2))))
                out.append("```")
                continue
            }
            // 跨行 $$ 块的开头
            if trimmed == "$$" { mathBody = []; continue }
            // 整段只有一个行内公式的段落
            if trimmed.hasPrefix("$"), trimmed.hasSuffix("$"), !trimmed.hasPrefix("$$"),
               trimmed.dropFirst().dropLast().contains("$") == false, trimmed.count > 2 {
                out.append("$" + mathBlock(String(trimmed.dropFirst().dropLast())) + "$")
                continue
            }
            out.append(taskListLine(line))
        }
        if let body = mathBody { out.append(contentsOf: ["$$"] + body) }  // 没闭合的 $$ 原样保留
        return out.joined(separator: "\n")
    }

    /// 把公式包进带对齐点的 `aligned` 环境（已含 `aligned` 的不动）。
    static func mathBlock(_ latex: String) -> String {
        let body = latex.trimmingCharacters(in: .whitespacesAndNewlines)
        if body.hasPrefix("\\begin{aligned}") { return body }
        return "\\begin{aligned}& " + body + "\\end{aligned}"
    }

    /// `- [ ] 事项` → `- ☐ 事项`；`- [x] 事项` → `- ☑ 事项`；有序列表同理。
    static func taskListLine(_ line: String) -> String {
        guard let range = line.range(of: #"\[([ xX])\] "#, options: .regularExpression) else { return line }
        let marker = line[range].dropFirst().first == " " ? "☐" : "☑"
        return line.replacingCharacters(in: range, with: "\(marker) ")
    }
}
