import SwiftUI

/// 悬浮玻璃导航的公共件：圆形玻璃按钮、胶囊玻璃标签。
/// 全部走 iOS 26 Liquid Glass，不自绘材质（GLOSSARY「悬浮玻璃导航」）。

struct GlassCapsule<Label: View>: View {
    @ViewBuilder var label: () -> Label

    var body: some View {
        label()
            .padding(.horizontal, 16)
            .padding(.vertical, 9)
            .glassEffect(.regular, in: .capsule)
    }
}

extension View {
    /// 列表行的笔记本徽章。
    func notebookBadge() -> some View {
        self.font(.caption2.weight(.medium))
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(.quaternary, in: .capsule)
            .foregroundStyle(.secondary)
    }
}
