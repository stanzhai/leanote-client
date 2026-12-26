import SwiftUI

/// 设置：系统 sheet（iOS 26 默认玻璃背景，不自绘）。
/// 账户 / 外观 / 语言 / 同步 / 滚动水波 / 关于。
struct SettingsSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(Prefs.self) private var prefs
    @Environment(\.dismiss) private var dismiss
    @State private var confirmLogout = false
    @State private var confirmResync = false
    @State private var cacheSize = ""

    var body: some View {
        NavigationStack {
            Form {
                Section("账户") {
                    LabeledContent("邮箱", value: model.account?.email ?? "")
                    LabeledContent("服务器", value: model.account?.host ?? "")
                }
                Section("外观") {
                    Picker("外观", selection: Binding(get: { prefs.appearance }, set: { prefs.appearance = $0 })) {
                        ForEach(Prefs.Appearance.allCases) { Text($0.title).tag($0) }
                    }
                    .pickerStyle(.segmented)
                }
                Section("语言") {
                    Picker("语言", selection: Binding(get: { prefs.language }, set: { prefs.language = $0 })) {
                        ForEach(Prefs.Language.allCases) { Text($0.title).tag($0) }
                    }
                    .pickerStyle(.segmented)
                }
                Section("同步") {
                    Button("立即同步") {
                        dismiss()
                        Task { await model.incrementalSync() }
                    }
                    Button("重新全量同步", role: .destructive) { confirmResync = true }
                    LabeledContent("缓存占用", value: cacheSize)
                }
                Section("阅读") {
                    Toggle("滚动水波", isOn: Binding(get: { prefs.scrollRipple }, set: { prefs.scrollRipple = $0 }))
                }
                Section {
                    Button("登出", role: .destructive) { confirmLogout = true }
                }
                Section("关于") {
                    LabeledContent("版本", value: Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "")
                    NavigationLink("开源许可") { LicensesView() }
                }
            }
            .navigationTitle("设置")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("完成") { dismiss() } }
            }
            .confirmationDialog("登出", isPresented: $confirmLogout, titleVisibility: .visible) {
                Button("登出并清除本地笔记", role: .destructive) {
                    dismiss()
                    model.logout()
                }
                Button("取消", role: .cancel) {}
            } message: {
                Text("本地笔记将被清除，外观与语言偏好保留。")
            }
            .confirmationDialog("重新全量同步", isPresented: $confirmResync, titleVisibility: .visible) {
                Button("清除并重新下载", role: .destructive) {
                    dismiss()
                    Task { await model.fullResync() }
                }
                Button("取消", role: .cancel) {}
            } message: {
                Text("本地笔记将被清空并重新下载。")
            }
            .task { cacheSize = ImageStore(host: "", token: "").cacheSizeDescription() }
        }
    }
}

/// 依赖与许可（spec「关于」）。
struct LicensesView: View {
    private static let items: [(name: String, license: String, url: String)] = [
        ("GRDB.swift", "MIT", "https://github.com/groue/GRDB.swift"),
        ("Textual", "MIT", "https://github.com/gonzalezreal/textual"),
        ("swiftui-math", "MIT", "https://github.com/gonzalezreal/swiftui-math"),
        ("swift-concurrency-extras", "MIT", "https://github.com/pointfreeco/swift-concurrency-extras"),
        ("Demark", "MIT", "https://github.com/steipete/Demark"),
    ]

    var body: some View {
        List(Self.items, id: \.name) { item in
            Link(destination: URL(string: item.url)!) {
                LabeledContent(item.name, value: item.license)
            }
        }
        .navigationTitle("开源许可")
        .navigationBarTitleDisplayMode(.inline)
    }
}
