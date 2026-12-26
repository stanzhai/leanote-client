import SwiftUI

/// 根：按应用状态切登录页 / 全量同步屏 / 主页。`-ripple-lab` 启动参数换成真机水波诊断页。
struct RootView: View {
    @State private var model = AppModel()

    var body: some View {
        Group {
            if CommandLine.arguments.contains("-ripple-lab") {
                RippleLabView()
            } else {
                switch model.phase {
                case .loggedOut(let message):
                    LoginView(message: message)
                case .loggingIn:
                    LoginView(message: nil, busy: true)
                case .fullSync(let progress):
                    SyncView(progress: progress, error: model.fullSyncError)
                case .ready:
                    HomeView()
                }
            }
        }
        .environment(model)
        .environment(Prefs.shared)
        .environment(\.locale, Prefs.shared.locale ?? Locale.current)
        .preferredColorScheme(Prefs.shared.appearance.colorScheme)
        .task { await model.restore() }
    }
}
