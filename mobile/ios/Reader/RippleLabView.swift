import SwiftUI
import Metal

/// 真机水波诊断页：`-ripple-lab` 启动时替代主界面。无线连接下命令行截不了真机屏幕，
/// 只能把各变体并排放一屏，由人对照。stdout 里顺带打印 shader 能否在设备上取到。
struct RippleLabView: View {
    private let sample = "# 标题\n\n正文 **粗体** `code`\n\n- 列表项\n- [x] 任务"

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 28) {
                Text("A 纯文本，无效果").font(.title2.bold())
                Divider()
                Text("B 纯文本，效果关闭（静止态）").font(.title2.bold())
                    .modifier(ScrollRippleEffect(amplitude: 0))
                Divider()
                Text("C 纯文本，效果开启 amp=10").font(.title2.bold())
                    .modifier(ScrollRippleEffect(amplitude: 10))
                Divider()
                Text("D 结构化正文 + 选择层，效果关闭").font(.title2.bold())
                NoteBodyView(markdown: sample)
                    .modifier(ScrollRippleEffect(amplitude: 0))
                Divider()
                Text("E 结构化正文 + 选择层，效果开启").font(.title2.bold())
                NoteBodyView(markdown: sample)
                    .modifier(ScrollRippleEffect(amplitude: 10))
                Divider()
                Text("F 结构化正文，无选择层，效果开启").font(.title2.bold())
                NoteBodyView(markdown: sample, selectable: false)
                    .modifier(ScrollRippleEffect(amplitude: 10))
                Divider()
                Text("G 选择层，无效果").font(.title2.bold())
                NoteBodyView(markdown: sample)
            }
            .padding(.horizontal, 20)
            .padding(.top, 80)
            .padding(.bottom, 60)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .onAppear {
            let device = MTLCreateSystemDefaultDevice()
            let function = try? device?.makeDefaultLibrary()?.makeFunction(name: "leanoteRipple")
            print("RIPPLELAB device=\(device?.name ?? "nil") shader=\(function == nil ? "missing" : "ok")")
        }
    }
}
