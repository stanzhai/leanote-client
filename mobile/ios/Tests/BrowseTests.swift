import Testing
import Foundation
@testable import Leanote

/// 笔记本树排序与孤儿隐藏（回归 mobile issue 15）、子树合计篇数、标签排序、搜索上限。
struct BrowseTests {
    private typealias Node = (id: String, title: String, parent: String, seq: Int64)

    @Test func notebookTreeIsParentFirstBySeqAndSkipsOrphans() {
        let input: [Node] = [
            ("read", "Reading", "", 2), ("work", "Work", "", 0), ("deep", "Deep", "meet", 0),
            ("inbox", "Inbox", "", 0), ("meet", "Meetings", "work", 1), ("lost", "Lost", "nowhere", 0),
        ]
        let tree = Store.notebookNodes(input, counts: ["work": 3])
        // 根按 Seq 稳定排序：Work(0)、Inbox(0)、Reading(2)；然后父先子后深度优先
        #expect(tree.map(\.title) == ["Work", "Meetings", "Deep", "Inbox", "Reading"])
        #expect(tree.map(\.depth) == [0, 1, 2, 0, 0])
        #expect(tree.map(\.count) == [3, 0, 0, 0, 0])
    }

    private func seededStore() throws -> Store {
        let store = try Store(url: FileManager.default.temporaryDirectory.appendingPathComponent("browse-\(UUID().uuidString).db"), userId: "u1")
        try store.applySyncNotebooks([
            .init(notebookId: "work", title: "Work", parentNotebookId: "", seq: 2, usn: 1, isDeleted: false, createdTime: 0, updatedTime: 0),
            .init(notebookId: "ios", title: "iOS", parentNotebookId: "work", seq: 1, usn: 2, isDeleted: false, createdTime: 0, updatedTime: 0),
            .init(notebookId: "inbox", title: "Inbox", parentNotebookId: "", seq: 1, usn: 3, isDeleted: false, createdTime: 0, updatedTime: 0),
        ])
        func note(_ id: String, _ nb: String, _ title: String, tags: [String], updated: Int64) -> NoteRow {
            NoteRow(noteId: id, notebookId: nb, title: title, tagsCSV: tags.joined(separator: ","), tagsRaw: tags.joined(separator: ","),
                    isMarkdown: true, isTrash: false, isBlog: false, isDeleted: false, usn: 0, createdTime: 0, updatedTime: updated)
        }
        try store.applySyncNotes([
            note("a", "work", "Work note", tags: ["ios", "swift"], updated: 10),
            note("b", "ios", "iOS note", tags: ["ios"], updated: 20),
            note("c", "inbox", "Inbox note", tags: ["ios", "swift", "设计"], updated: 30),
        ])
        return store
    }

    @Test func subtreeCountsIncludeDescendantsAndDirectListsStayDirect() throws {
        let store = try seededStore()
        let tree = try store.notebookTree()
        #expect(tree.map(\.title) == ["Inbox", "Work", "iOS"])
        #expect(tree.map(\.count) == [1, 2, 1])
        #expect(try store.notes(notebookId: "work").map(\.noteId) == ["a"])
        #expect(try store.notes(notebookId: "ios").map(\.noteId) == ["b"])
        #expect(try store.notebookPath(id: "ios") == ["Work", "iOS"])
    }

    @Test func tagCountsSortByCountThenName() throws {
        let store = try seededStore()
        #expect(try store.tagCounts().map(\.tag) == ["ios", "swift", "设计"])
        #expect(try store.notes(tag: "设计").map(\.noteId) == ["c"])
    }

    @Test func searchLimitCapsResults() throws {
        let store = try seededStore()
        for i in 0..<60 {
            try store.applySyncNotes([NoteRow(noteId: "n\(i)", notebookId: "inbox", title: "重复 \(i)", tagsCSV: "", tagsRaw: "",
                                              isMarkdown: true, isTrash: false, isBlog: false, isDeleted: false, usn: 0, createdTime: 0, updatedTime: 0)])
            try store.setNoteContent(serverNoteId: "n\(i)", content: "常见词语", updatedTime: nil)
        }
        #expect(try Search.search(store, query: "常见", limit: 50).count == 50)
        #expect(try Search.search(store, query: "常见", limit: 20).count == 20)
    }
}
