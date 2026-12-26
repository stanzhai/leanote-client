import Foundation

/// 路由：阅读屏、笔记本下钻、标签下钻。
enum Route: Hashable {
    case reader(String)
    case notebook(String)
    case tag(String)
}
