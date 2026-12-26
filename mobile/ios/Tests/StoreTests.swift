import Testing
import Foundation
import GRDB
@testable import Leanote

/// 本地库：表结构、upsert、FTS、旧库复用与明文 token 迁移。
struct StoreTests {
    private func temporaryStore() throws -> (Store, URL) {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("leanote-\(UUID().uuidString).db")
        return (try Store(url: url, userId: "user1"), url)
    }

    private func note(_ id: String, notebook: String, title: String, tags: [String], usn: Int64, updated: Int64) -> NoteRow {
        NoteRow(noteId: id, notebookId: notebook, title: title, tagsCSV: tags.joined(separator: ","), tagsRaw: tags.joined(separator: ","),
                isMarkdown: true, isTrash: false, isBlog: false, isDeleted: false, usn: usn, createdTime: 0, updatedTime: updated)
    }

    @Test func freshDatabaseReachesSchemaVersion3() throws {
        let (store, url) = try temporaryStore()
        let version = try store.db.read { try Int32.fetchOne($0, sql: "PRAGMA user_version") }
        #expect(version == 3)
        try FileManager.default.removeItem(at: url)
    }

    @Test func syncUpsertsThenSearchAndRecent() throws {
        let (store, _) = try temporaryStore()
        try store.applySyncNotebooks([NotebookRow(notebookId: "nb1", title: "AI札", parentNotebookId: "", seq: 1, usn: 1, isDeleted: false, createdTime: 0, updatedTime: 0)])
        try store.applySyncNotes([
            note("n1", notebook: "nb1", title: "FTS5 bigram 分词", tags: ["ios", "搜索"], usn: 4, updated: 20),
            note("n2", notebook: "nb1", title: "周会纪要", tags: [], usn: 5, updated: 10),
            note("n3", notebook: "nb1", title: "已删", tags: [], usn: 6, updated: 30),
        ])
        try store.applySyncTags([TagRow(tag: "ios", usn: 7, isDeleted: false)])
        try store.setNoteContent(serverNoteId: "n1", content: "# FTS5 bigram 分词\n\n中文两字一组。", updatedTime: nil)
        // 增量删除按 ServerNoteId
        try store.db.write { try $0.execute(sql: "DELETE FROM notes WHERE ServerNoteId=?", arguments: ["n3"]) }

        let recent = try store.recentNotes()
        #expect(recent.map(\.noteId) == ["n1", "n2"])
        #expect(recent[0].desc == "FTS5 bigram 分词  中文两字一组。")
        #expect(recent[0].tags == ["ios", "搜索"])

        let hits = try Search.search(store, query: "分词", limit: 20)
        #expect(hits.map(\.note.noteId) == ["n1"])
        #expect(hits[0].excerpt.contains("分词"))
        #expect(try Search.search(store, query: "不存在的词", limit: 20).isEmpty)
        // reconcile：正文直接改了库也要能搜到
        try store.db.write { try $0.execute(sql: "UPDATE notes SET Content='独特关键词' WHERE NoteId='n2'") }
        #expect(try Search.search(store, query: "独特", limit: 20).isEmpty)
        try store.setNoteContent(serverNoteId: "n2", content: "独特关键词", updatedTime: nil)
        #expect(try Search.search(store, query: "独特", limit: 20).map(\.note.noteId) == ["n2"])
        // 标签表：Count 恒为 1，冲突按 (UserId, Tag)
        try store.applySyncTags([TagRow(tag: "ios", usn: 9, isDeleted: true)])
        let tags = try store.db.read { try Row.fetchAll($0, sql: "SELECT Tag, Count, LocalIsDelete, Usn FROM tags") }
        #expect(tags.count == 1)
        #expect(tags[0]["Count"] as Int == 1 && tags[0]["LocalIsDelete"] as Int == 1 && tags[0]["Usn"] as Int64 == 9)
    }

    /// 多词查询按段取交集；标题命中的在前（标题短的在前），正文命中的在后，与 Rust 核心同序。
    @Test func searchMultiWordAndTitleHitsLead() throws {
        let (store, url) = try temporaryStore()
        try store.applySyncNotebooks([NotebookRow(notebookId: "nb1", title: "GTD", parentNotebookId: "", seq: 1, usn: 1, isDeleted: false, createdTime: 0, updatedTime: 0)])
        try store.applySyncNotes([
            note("t1", notebook: "nb1", title: "This week of StarGraph", tags: [], usn: 1, updated: 10),
            note("t2", notebook: "nb1", title: "This week", tags: [], usn: 2, updated: 20),
            note("t3", notebook: "nb1", title: "Journal", tags: [], usn: 3, updated: 30),
            note("t4", notebook: "nb1", title: "weekend only", tags: [], usn: 4, updated: 40),
        ])
        try store.setNoteContent(serverNoteId: "t1", content: "week week", updatedTime: nil)
        try store.setNoteContent(serverNoteId: "t3", content: String(repeating: "week ", count: 50), updatedTime: nil)
        try store.setNoteContent(serverNoteId: "t4", content: "no other word", updatedTime: nil)
        // 缺任何一个词都不命中
        #expect(try Search.search(store, query: "this week", limit: 20).map(\.note.noteId) == ["t2", "t1"])
        // 关键词密集的正文在 BM25 下压过短标题，仍排在全部标题命中之后；上限截不掉标题命中
        #expect(try Search.search(store, query: "week", limit: 20).map(\.note.noteId) == ["t2", "t4", "t1", "t3"])
        #expect(try Search.search(store, query: "week", limit: 1).map(\.note.noteId) == ["t2"])
        try FileManager.default.removeItem(at: url)
    }

    @Test func oldDatabaseIsReusedAndPlaintextTokenMigrated() throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("leanote-old-\(UUID().uuidString).db")
        let queue = try DatabaseQueue(path: url.path)
        try queue.write { db in
            try db.execute(sql: "CREATE TABLE accounts (UserId TEXT PRIMARY KEY, Email TEXT NOT NULL DEFAULT '', Username TEXT NOT NULL DEFAULT '', Host TEXT NOT NULL DEFAULT '', Token TEXT NOT NULL DEFAULT '', LastSyncUsn INTEGER NOT NULL DEFAULT -1, IsActive INTEGER NOT NULL DEFAULT 0)")
            try db.execute(sql: "INSERT INTO accounts (UserId, Email, Host, Token, LastSyncUsn, IsActive) VALUES ('u1','e@x','https://h','secret-token',77,1)")
            try db.execute(sql: "PRAGMA user_version=2")
        }
        let found = try Store.activeAccount(at: url)
        #expect(found?.account.userId == "u1" && found?.plaintextToken == "secret-token")

        let store = try Store(url: url, userId: "u1")
        let version = try store.db.read { try Int32.fetchOne($0, sql: "PRAGMA user_version") }
        #expect(version == 3)
        #expect(try store.lastSyncUsn() == 77)
        try store.blankPlaintextToken()
        let token: String = try store.db.read { try String.fetchOne($0, sql: "SELECT Token FROM accounts WHERE IsActive=1") ?? "" }
        #expect(token.isEmpty)
    }

    private final class FailProtocol: URLProtocol {
        override class func canInit(with request: URLRequest) -> Bool { true }
        override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
        override func startLoading() { client?.urlProtocol(self, didFailWithError: URLError(.notConnectedToInternet)) }
        override func stopLoading() {}
    }

    /// 回归：token 已在 Keychain（迁移分支不走）时启动，本地库也必须打开，否则「立即同步」报 no store → 误提示离线。
    @MainActor @Test func restoreOpensStoreWhenTokenAlreadyInKeychain() async throws {
        let (store, url) = try temporaryStore()
        try store.upsertAccount(.init(userId: "user1", email: "e", username: "u", host: "https://h.invalid"))
        let config = URLSessionConfiguration.ephemeral
        config.protocolClasses = [FailProtocol.self]
        let model = AppModel(databaseURL: url, session: URLSession(configuration: config), token: { _ in "t" },
                             setToken: { _, _ in }, deleteToken: { _ in })
        await model.restore()
        #expect(model.phase == .ready)
        #expect(model.store != nil)
    }

    @Test func wipeKeepsAccountsButClearsNotes() throws {
        let (store, _) = try temporaryStore()
        try store.upsertAccount(.init(userId: "user1", email: "e", username: "u", host: "https://h"))
        try store.applySyncNotes([note("n1", notebook: "nb", title: "t", tags: [], usn: 1, updated: 1)])
        try store.wipe()
        #expect(try store.recentNotes().isEmpty)
        #expect(try store.lastSyncUsn() == -1)
    }
}
