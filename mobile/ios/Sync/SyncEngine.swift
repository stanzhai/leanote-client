import Foundation
import GRDB

/// 拉取同步状态机，移植自 `crates/leanote-core/src/sync.rs` 的 `full_sync` / `incr_sync`（只拉不推）。
/// 与 Rust 侧的唯一差异：全量同步的正文拉取改为 6 路并发（spec「同步」）。

struct SyncStats: Sendable, Equatable {
    var notebooks = 0
    var notes = 0
    var contents = 0
    var tags = 0
    var contentFailures: [String] = []
}

/// 同步屏与增量提示用的进度快照。
struct SyncProgress: Sendable, Equatable {
    var phase: Phase
    /// 正文阶段：已完成 / 总数。概览阶段两者为 0。
    var contentDone = 0
    var contentTotal = 0

    enum Phase: Sendable, Equatable {
        case overview
        case contents
        case done(SyncStats)
    }
}

struct SyncEngine: Sendable {
    static let contentConcurrency = 6

    let api: ApiClient
    let store: Store
    /// 每个阶段变化时调用一次（概览拉完、正文每完成一篇、结束）。
    var progress: @Sendable (SyncProgress) async -> Void

    /// 概览分页循环（sync.rs:843-867）：空页即止；不足一页也止；否则以末行 Usn 继续。
    private func pullOverview(_ kind: Kind, from startUsn: Int64, into stats: inout SyncStats) async throws {
        var usn = startUsn
        while true {
            let count: Int, lastUsn: Int64
            switch kind {
            case .notebook:
                let page = try await api.notebooks(afterUsn: usn)
                try store.applySyncNotebooks(page)
                stats.notebooks += page.count
                count = page.count; lastUsn = page.last?.usn ?? 0
            case .note:
                let page = try await api.notes(afterUsn: usn)
                try store.applySyncNotes(page)
                stats.notes += page.count
                count = page.count; lastUsn = page.last?.usn ?? 0
            case .tag:
                let page = try await api.tags(afterUsn: usn)
                try store.applySyncTags(page)
                stats.tags += page.count
                count = page.count; lastUsn = page.last?.usn ?? 0
            }
            if count == 0 || count < Int(ApiClient.maxEntry) { break }
            usn = lastUsn
        }
    }

    private enum Kind { case notebook, note, tag }

    /// 全量同步（sync.rs:843-909）。
    func fullSync() async throws -> SyncStats {
        var stats = SyncStats()
        await progress(SyncProgress(phase: .overview))
        for kind in [Kind.notebook, .note, .tag] {
            try await pullOverview(kind, from: -1, into: &stats)
        }
        try await fetchAllContent(into: &stats)
        try store.setLastSyncUsn(try await api.syncState())
        await progress(SyncProgress(phase: .done(stats)))
        return stats
    }

    /// 增量同步（sync.rs:1082-1201，只拉路径）。
    func incrSync() async throws -> SyncStats {
        var stats = SyncStats()
        let last = try store.lastSyncUsn()
        let serverUsn = try await api.syncState()
        if serverUsn > last {
            try await pullOverview(.notebook, from: last, into: &stats)
            try await pullOverview(.tag, from: last, into: &stats)
            var usn = last
            var targets = try store.notesNeedingContent()
            loop: while true {
                let page = try await api.notes(afterUsn: usn)
                for row in page {
                    stats.notes += 1
                    let target = try applyIncrementalNote(row)
                    if let target, !targets.contains(where: { $0.serverNoteId == target.serverNoteId }) { targets.append(target) }
                }
                if page.isEmpty || page.count < Int(ApiClient.maxEntry) { break loop }
                usn = page.last?.usn ?? usn
            }
            try await fetchContent(targets, into: &stats)
            try store.setLastSyncUsn(try await api.syncState())
        } else if serverUsn == last {
            // 陈旧正文修复：本地干净但服务器更新时间更新的，重新拉正文。
            var usn: Int64 = -1
            var stale: [Store.ContentTarget] = []
            while true {
                let page = try await api.notes(afterUsn: usn)
                stale += try staleBodies(page)
                if page.isEmpty || page.count < Int(ApiClient.maxEntry) { break }
                usn = page.last?.usn ?? usn
            }
            if !stale.isEmpty { try await fetchContent(stale, into: &stats) }
        }
        return stats
    }

    /// `apply_incr_notes` 的单行逻辑（sync.rs:1530-1595）；本地只读，没有脏行，因此只需：
    /// 删除 → 按服务器 id 删；无本地行 → 全量语义插入；否则更新元数据并标记要重拉正文。
    private func applyIncrementalNote(_ row: NoteRow) throws -> Store.ContentTarget? {
        if row.isDeleted {
            try store.db.write { db in
                try db.execute(sql: "DELETE FROM notes WHERE ServerNoteId=?", arguments: [row.noteId])
            }
            return nil
        }
        let exists = try store.db.read { db in
            try Bool.fetchOne(db, sql: "SELECT EXISTS(SELECT 1 FROM notes WHERE ServerNoteId=?)", arguments: [row.noteId]) ?? false
        }
        if !exists {
            try store.applySyncNotes([row])
        } else {
            try store.applyNoteMetadata(row)
        }
        return Store.ContentTarget(serverNoteId: row.noteId, title: row.title, updatedTime: nil)
    }

    /// `stale_bodies`（sync.rs:1801-1817）。
    private func staleBodies(_ rows: [NoteRow]) throws -> [Store.ContentTarget] {
        try store.db.read { db in
            var out: [Store.ContentTarget] = []
            for row in rows where !row.noteId.isEmpty && !row.isDeleted {
                guard let local = try Row.fetchOne(db, sql: "SELECT UpdatedTime FROM notes WHERE ServerNoteId=? AND IsDirty=0", arguments: [row.noteId]),
                      let updated: Int64 = local["UpdatedTime"], updated < row.updatedTime else { continue }
                out.append(Store.ContentTarget(serverNoteId: row.noteId, title: row.title, updatedTime: row.updatedTime))
            }
            return out
        }
    }

    /// 正文阶段：`notes_needing_content` 全部回填，6 路并发；单篇失败不中断，记入 `content_failures`。
    private func fetchAllContent(into stats: inout SyncStats) async throws {
        let targets = try store.notesNeedingContent()
        try await fetchContent(targets, into: &stats)
    }

    private func fetchContent(_ targets: [Store.ContentTarget], into stats: inout SyncStats) async throws {
        await progress(SyncProgress(phase: .contents, contentDone: 0, contentTotal: targets.count))
        var done = 0
        var failures: [String] = []
        var iterator = targets.makeIterator()
        await withTaskGroup(of: String?.self) { group in
            var running = 0
            func add(_ next: Store.ContentTarget?) {
                guard let next else { return }
                group.addTask {
                    do {
                        let content = try await self.api.noteContent(noteId: next.serverNoteId)
                        try self.store.setNoteContent(serverNoteId: next.serverNoteId, content: content, updatedTime: next.updatedTime)
                        return nil
                    } catch {
                        let message = (error as? SyncError)?.message ?? "\(error)"
                        return "\(message); note 「\(next.title)」"
                    }
                }
                running += 1
            }
            while running < Self.contentConcurrency, let next = iterator.next() { add(next) }
            while let failure = await group.next() {
                running -= 1
                done += 1
                if let failure { failures.append(failure) } else { stats.contents += 1 }
                let snapshot = SyncProgress(phase: .contents, contentDone: done, contentTotal: targets.count)
                await self.progress(snapshot)
                if let next = iterator.next() { add(next) }
            }
        }
        stats.contentFailures += failures
    }
}
