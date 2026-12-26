import SwiftUI

/// 滚动水波（GLOSSARY「滚动水波」）：把阅读屏的整个可视区域当作水面上的倒影，
/// 滚动时水面起波，整块倒影折射晃动并带轻微明暗闪动；静止时效果关闭（没有滤镜层）。
/// 振幅由 ReaderView 根据滚动速度给出；本视图只负责按时间驱动 shader。
struct ScrollRippleEffect: ViewModifier {
    let amplitude: CGFloat


    func body(content: Content) -> some View {
        // 模拟器跑不了 Metal 拼接 shader：只要挂着 visualEffect（哪怕 isEnabled: false）整块就是空白，所以整体不挂
        #if targetEnvironment(simulator)
        content
        #else
        let enabled = amplitude >= 0.3
        return TimelineView(.animation(minimumInterval: 1.0 / 120.0, paused: !enabled)) { timeline in
            let t = timeline.date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: 1000)
            content.visualEffect { view, _ in
                view.layerEffect(
                    ShaderLibrary.leanoteRipple(.float(t), .float(amplitude)),
                    maxSampleOffset: CGSize(width: 16, height: 16),
                    isEnabled: enabled
                )
            }
        }
        #endif
    }
}

/// 振幅包络：滚动时起波（速度越快越大，上限 10pt），停止后约 0.5s 衰减回平。
@MainActor
@Observable
final class RippleEnvelope {
    static let maxAmplitude: CGFloat = 10

    private(set) var amplitude: CGFloat = 0
    private var decay: Task<Void, Never>?

    /// 由 `onScrollGeometryChange` 每帧调用；`delta` 是这一帧的滚动位移（pt）。
    func scrollDelta(_ delta: CGFloat) {
        guard delta.magnitude > 0.5 else { return }
        decay?.cancel()
        withAnimation(.easeOut(duration: 0.08)) {
            amplitude = min(Self.maxAmplitude, max(amplitude, delta.magnitude * 1.2))
        }
        decay = Task {
            try? await Task.sleep(for: .milliseconds(120))
            guard !Task.isCancelled else { return }
            withAnimation(.easeOut(duration: 0.5)) { amplitude = 0 }
        }
    }
}
