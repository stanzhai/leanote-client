import SwiftUI

/// 全量同步屏：进度 → 完成摘要 →「开始使用」；失败可重试。
struct SyncView: View {
    let progress: SyncProgress
    let error: String?

    @Environment(AppModel.self) private var model

    var body: some View {
        NavigationStack {
            VStack(spacing: 24) {
                Spacer()
                Image(systemName: "arrow.triangle.2.circlepath")
                    .font(.system(size: 44, weight: .light))
                    .foregroundStyle(.secondary)
                Text(heading)
                    .font(.title2.weight(.semibold))

                if let error {
                    Text(error)
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                        .padding(.horizontal, 32)
                    Button("重试") { Task { await model.fullSync() } }
                        .buttonStyle(.glassProminent)
                } else {
                    switch progress.phase {
                    case .overview:
                        ProgressView()
                    case .contents:
                        VStack(spacing: 8) {
                            ProgressView(value: Double(progress.contentDone), total: Double(max(progress.contentTotal, 1)))
                            Text("正在下载正文 \(progress.contentDone) / \(progress.contentTotal)")
                                .font(.footnote.monospacedDigit())
                                .foregroundStyle(.secondary)
                        }
                        .padding(.horizontal, 48)
                    case .done(let stats):
                        VStack(spacing: 6) {
                            summaryRow("笔记", stats.notes)
                            summaryRow("笔记本", stats.notebooks)
                            summaryRow("标签", stats.tags)
                            summaryRow("正文", stats.contents)
                        }
                        .font(.body)
                        Button("开始使用") { model.finishFullSync() }
                            .buttonStyle(.glassProminent)
                            .padding(.top, 8)
                    }
                }
                Spacer()
            }
            .padding(.bottom, 48)
            .navigationBarTitleDisplayMode(.inline)
        }
    }

    private var heading: LocalizedStringKey {
        if error != nil { return "同步失败" }
        if case .done = progress.phase { return "同步完成" }
        return "正在同步…"
    }

    private func summaryRow(_ label: LocalizedStringKey, _ value: Int) -> some View {
        HStack {
            Text(label).foregroundStyle(.secondary)
            Spacer()
            Text(value, format: .number).monospacedDigit()
        }
        .frame(maxWidth: 240)
    }
}
