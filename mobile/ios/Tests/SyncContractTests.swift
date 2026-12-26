import Testing
import Foundation
@testable import Leanote

/// 对 `fake-server` 独立进程的契约测试：模拟器与 Mac 共享 127.0.0.1，
/// 由 `mobile/ios/build-local.sh test` 先起 `cargo run -p leanote-fakeserver --bin fake-server`。
/// 服务地址来自环境变量 `FAKE_SERVER_URL`；连不上则跳过。
struct SyncContractTests {
    private static let url = ProcessInfo.processInfo.environment["FAKE_SERVER_URL"] ?? "http://127.0.0.1:18099"
    private static let email = "user@example.com"
    private static let password = "right-password"

    private func temporaryStore() throws -> Store {
        try Store(url: FileManager.default.temporaryDirectory.appendingPathComponent("contract-\(UUID().uuidString).db"), userId: "user1")
    }

    private func engine(_ store: Store, token: String) -> SyncEngine {
        SyncEngine(api: ApiClient(host: Self.url, token: token), store: store, progress: { _ in })
    }

    @Test func loginFullSyncThenIncremental() async throws {
        let api = ApiClient(host: Self.url, token: "")
        let login = try await api.login(email: Self.email, password: Self.password)
        #expect(login.userId == "user1" && !login.token.isEmpty)

        let store = try temporaryStore()
        try store.upsertAccount(.init(userId: login.userId, email: login.email, username: login.username, host: Self.url))
        let phases = Locked<[SyncProgress.Phase]>([])
        let lastContents = Locked(SyncProgress(phase: .contents))
        let engine = SyncEngine(api: api.with(token: login.token), store: store, progress: { p in
            if case .contents = p.phase { lastContents.value = p } else { phases.value.append(p.phase) }
        })

        let stats = try await engine.fullSync()
        #expect(stats.notebooks == 3)
        #expect(stats.notes == 5)
        #expect(stats.contents == 5)
        #expect(stats.tags == 4)
        #expect(stats.contentFailures.isEmpty)
        #expect(phases.value.first == .overview && phases.value.last == .done(stats))
        #expect(lastContents.value.contentDone == 5 && lastContents.value.contentTotal == 5)
        #expect(try store.lastSyncUsn() == 9)
        let recent = try store.recentNotes()
        #expect(recent.count == 5)
        #expect(recent.first?.title == "FTS5 bigram")
        #expect(try Search.search(store, query: "并发", limit: 20).map(\.note.noteId) == ["n3"])

        // 再跑一次增量：服务器没有新东西，不应有改动也不应报错
        let again = try await engine.incrSync()
        #expect(again == SyncStats())
    }

    @Test func wrongPasswordAndBadToken() async throws {
        do {
            _ = try await ApiClient(host: Self.url, token: "").login(email: Self.email, password: "wrong")
            Issue.record("错误密码不应登录成功")
        } catch let error as SyncError {
            #expect(error.message == "WrongPassword")
        }
        do {
            _ = try await ApiClient(host: Self.url, token: "bad").syncState()
            Issue.record("坏 token 不应通过")
        } catch let error as SyncError {
            #expect(error.isNotLogin)
        }
    }
}

/// 跨并发域收集进度用的最小锁盒。
final class Locked<Value>: @unchecked Sendable {
    private let lock = NSLock()
    private var storage: Value
    init(_ value: Value) { storage = value }
    var value: Value {
        get { lock.lock(); defer { lock.unlock() }; return storage }
        set { lock.lock(); defer { lock.unlock() }; storage = newValue }
    }
}

private extension ApiClient {
    func with(token: String) -> ApiClient { ApiClient(host: host, token: token, session: session) }
}
