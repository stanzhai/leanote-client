import SwiftUI

/// 应用状态机：登录 → 全量同步 → 就绪；就绪后的增量同步静默进行，结果用一条提示显示。
@MainActor
@Observable
final class AppModel {
    enum Phase: Equatable {
        case loggedOut(message: String?)
        case loggingIn
        case fullSync(SyncProgress)
        case ready
    }

    /// 顶部短暂显示的提示（离线、增量结果）。
    struct Notice: Equatable, Identifiable {
        enum Kind { case offline, info }
        let id = UUID()
        let kind: Kind
        let text: String
    }

    private(set) var phase: Phase = .loggedOut(message: nil)
    private(set) var account: Store.Account?
    private(set) var store: Store?
    private(set) var lastSyncAt: Date?
    private(set) var fullSyncError: String?
    private(set) var isSyncing = false
    var notice: Notice?

    /// 数据库 URL 与 Store 用例可注入，供单测使用。
    let databaseURL: URL
    let keychainToken: (String) -> String?
    private let keychainSet: (String, String) throws -> Void
    private let keychainDelete: (String) -> Void
    private let session: URLSession

    init(databaseURL: URL = try! Store.defaultURL(), session: URLSession = .shared,
         token: @escaping (String) -> String? = Keychain.token(for:),
         setToken: @escaping (String, String) throws -> Void = Keychain.setToken,
         deleteToken: @escaping (String) -> Void = Keychain.deleteToken(for:)) {
        // UI 测试用 `-reset-state` 清掉本地库，保证每次从登录页开始。
        if CommandLine.arguments.contains("-reset-state") {
            for suffix in ["", "-wal", "-shm"] {
                try? FileManager.default.removeItem(at: URL(fileURLWithPath: databaseURL.path + suffix))
            }
            if let domain = Bundle.main.bundleIdentifier { UserDefaults.standard.removePersistentDomain(forName: domain) }
        }
        self.databaseURL = databaseURL
        self.session = session
        self.keychainToken = token
        self.keychainSet = setToken
        self.keychainDelete = deleteToken
    }

    private func makeAPI() throws -> ApiClient {
        guard let account else { throw SyncError.unconnected("no account") }
        guard let token = keychainToken(account.userId), !token.isEmpty else { throw SyncError.api("NOTLOGIN") }
        return ApiClient(host: account.host, token: token, session: session)
    }

    private func makeEngine(progress: @escaping @Sendable (SyncProgress) async -> Void) throws -> SyncEngine {
        guard let store else { throw SyncError.unconnected("no store") }
        return SyncEngine(api: try makeAPI(), store: store, progress: progress)
    }

    // MARK: - 启动

    /// 打开 Rust 版留下的库（表结构一致）：有活动账户且 token 可用就走增量；否则回登录页。
    func restore() async {
        guard let found = try? Store.activeAccount(at: databaseURL) else {
            phase = .loggedOut(message: nil)
            return
        }
        account = found.account
        if keychainToken(found.account.userId) == nil, !found.plaintextToken.isEmpty {
            // 旧库明文 token → Keychain
            if (try? keychainSet(found.plaintextToken, found.account.userId)) != nil {
                if let store = try? openStore() { try? store.blankPlaintextToken() }
            }
        }
        // token 已在 Keychain 时上面的分支不走，库仍要打开，否则同步报 no store
        _ = try? openStore()
        guard (try? makeAPI()) != nil else {
            phase = .loggedOut(message: "登录已失效，请重新登录".localized)
            return
        }
        phase = .ready
        await incrementalSync()
    }

    private func openStore() throws -> Store {
        guard let account else { throw SyncError.unconnected("no account") }
        let store = try Store(url: databaseURL, userId: account.userId)
        self.store = store
        return store
    }

    // MARK: - 登录 / 登出

    func login(host rawHost: String, email: String, password: String) async {
        guard let host = ApiClient.normalizeHost(rawHost) else {
            phase = .loggedOut(message: "服务器地址不正确".localized)
            return
        }
        phase = .loggingIn
        do {
            let result = try await ApiClient(host: host, token: "", session: session).login(email: email.trimmingCharacters(in: .whitespaces), password: password)
            let account = Store.Account(userId: result.userId, email: result.email, username: result.username, host: host)
            self.account = account
            try keychainSet(result.token, account.userId)
            try openStore().upsertAccount(account)
            await fullSync()
        } catch {
            phase = .loggedOut(message: Self.loginErrorMessage(error))
        }
    }

    static func loginErrorMessage(_ error: Error) -> String {
        let message = (error as? SyncError)?.message ?? "\(error)"
        if case .unconnected = error as? SyncError { return "无法连接服务器".localized }
        if message == "WrongPassword" || message == "LoginFailed" { return "邮箱或密码错误".localized }
        if !(error is SyncError) { return "无法保存登录凭据".localized }
        return message
    }

    /// 登出：弹确认后调用；清本地笔记库与缓存，删 Keychain token，只留外观 / 语言偏好。
    func logout() {
        if let account {
            keychainDelete(account.userId)
            try? store?.wipe()
        }
        store = nil
        self.account = nil
        lastSyncAt = nil
        phase = .loggedOut(message: nil)
    }

    // MARK: - 同步

    func fullSync() async {
        fullSyncError = nil
        phase = .fullSync(SyncProgress(phase: .overview))
        do {
            let engine = try makeEngine { [weak self] p in
                await MainActor.run { self?.phase = .fullSync(p) }
            }
            _ = try await engine.fullSync()
            lastSyncAt = .now
            // 停在完成摘要，等用户点「开始使用」
        } catch {
            fullSyncError = Self.syncErrorMessage(error)
        }
    }

    /// 设置里的「重新全量同步」：清空本地笔记库后走全量同步屏。
    func fullResync() async {
        try? store?.wipe()
        await fullSync()
    }

    /// 同步屏「开始使用」。
    func finishFullSync() {
        guard case .fullSync(let progress) = phase, case .done = progress.phase else { return }
        phase = .ready
    }

    /// 启动、下拉刷新、「立即同步」共用；静默进行，结果走提示。
    @discardableResult
    func incrementalSync() async -> SyncStats? {
        guard !isSyncing, phase == .ready else { return nil }
        isSyncing = true
        defer { isSyncing = false }
        do {
            let stats = try await makeEngine { _ in }.incrSync()

            lastSyncAt = .now
            let added = stats.notes + stats.notebooks + stats.tags
            if added > 0 { show(.init(kind: .info, text: String(localized: "+\(added) 篇"))) }
            if !stats.contentFailures.isEmpty { show(.init(kind: .info, text: String(localized: "\(stats.contentFailures.count) 篇正文拉取失败"))) }
            return stats
        } catch {
            if (error as? SyncError)?.isNotLogin == true {
                logout()
                phase = .loggedOut(message: "登录已失效，请重新登录".localized)
            } else if case .unconnected = error as? SyncError {
                show(.init(kind: .offline, text: "离线 · 显示本地内容".localized))
            } else {
                show(.init(kind: .info, text: Self.syncErrorMessage(error)))
            }
            return nil
        }
    }

    static func syncErrorMessage(_ error: Error) -> String {
        let message = (error as? SyncError)?.message ?? "\(error)"
        if case .unconnected = error as? SyncError { return "无法连接服务器".localized }
        return message
    }


    func show(_ notice: Notice) {
        withAnimation(.snappy) { self.notice = notice }
        Task {
            try? await Task.sleep(for: .seconds(3))
            if self.notice?.id == notice.id { withAnimation(.snappy) { self.notice = nil } }
        }
    }
}

