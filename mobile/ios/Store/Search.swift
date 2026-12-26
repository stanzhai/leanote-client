import Foundation
import GRDB

/// FTS5 bigram 搜索，逐函数移植自 `crates/leanote-core/src/search.rs` 与 `lib.rs` 的 excerpt。
enum Search {
    static let recentLimit = 20

    /// 索引分词（search.rs:32-58）：字母数字连续段先出单字再出相邻双字；`"笔记搜索"` → `笔 记 搜 索 笔记 记搜 搜索`。
    static func bigramTokenize(_ text: String) -> [String] {
        var out: [String] = []
        var run: [Character] = []
        func flush() {
            if run.count == 1 {
                out.append(String(run[0]))
            } else if run.count > 1 {
                out.append(contentsOf: run.map(String.init))
                for i in 0..<(run.count - 1) {
                    out.append(String([run[i], run[i + 1]]))
                }
            }
            run.removeAll(keepingCapacity: true)
        }
        for c in text {
            if c.isNumber || c.isLetter {
                run.append(contentsOf: String(c).lowercased())
            } else {
                flush()
            }
        }
        flush()
        return out
    }

    /// 查询分词（search.rs `query_phrases`）：每个字母数字连续段一组，只出双字；单字段出单字。
    /// `"Meeting"` → `[["me","ee","et","ti","in","ng"]]`。段与段各自成短语：索引里下一段的单字夹在
    /// 两段的双字之间，跨词边界的短语永远匹配不上（`"this week"` 曾因此搜不到 `This week`）。
    static func queryPhrases(_ query: String) -> [[String]] {
        var out: [[String]] = []
        var run: [Character] = []
        func flush() {
            if run.count == 1 {
                out.append([String(run[0])])
            } else if run.count > 1 {
                out.append((0..<(run.count - 1)).map { String([run[$0], run[$0 + 1]]) })
            }
            run.removeAll(keepingCapacity: true)
        }
        for c in query {
            if c.isNumber || c.isLetter {
                run.append(contentsOf: String(c).lowercased())
            } else {
                flush()
            }
        }
        flush()
        return out
    }

    /// MATCH 表达式（search.rs `fts_expr`）：每段一个双引号短语，段间 AND——`"this week"` 命中同时含两个词的笔记。
    static func ftsExpr(_ query: String) -> String? { matchExpr(query, column: "") }

    /// 同一匹配限定标题列（search.rs `title_expr`）：标题单独满足查询。
    static func titleExpr(_ query: String) -> String? { matchExpr(query, column: "title:") }

    private static func matchExpr(_ query: String, column: String) -> String? {
        let phrases = queryPhrases(query)
        return phrases.isEmpty ? nil : phrases.map { "\(column)\"\($0.joined(separator: " "))\"" }.joined(separator: " ")
    }

    /// 去掉 HTML 标签并还原常见实体（search.rs:119-138）。
    static func stripHTML(_ html: String) -> String {
        var out = ""
        var inTag = false
        for c in html {
            if c == "<" {
                inTag = true
            } else if c == ">" {
                inTag = false
                out.append(" ")
            } else if !inTag {
                out.append(c)
            }
        }
        for (entity, replacement) in [("&nbsp;", " "), ("&amp;", "&"), ("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&#39;", "'")] {
            out = out.replacingOccurrences(of: entity, with: replacement)
        }
        return out
    }

    static func plainText(_ content: String, isMarkdown: Bool) -> String {
        isMarkdown ? content : stripHTML(content)
    }

    /// `plain_desc`（lib.rs:1485）：换行换空格，去掉 `#`，取前 50 个字符，两端去空白。
    static func plainDesc(_ content: String) -> String {
        String(content.replacingOccurrences(of: "\n", with: " ").replacingOccurrences(of: "#", with: "")
            .unicodeScalars.prefix(50).map(Character.init)).trimmingCharacters(in: .whitespaces)
    }

    // MARK: - 索引写入（search.rs:147-194）

    static func updateFTS(_ db: Database, noteId: String, title: String, body: String, tags: String) throws {
        try db.execute(sql: "DELETE FROM notes_fts WHERE note_id=?", arguments: [noteId])
        try db.execute(sql: "INSERT INTO notes_fts (note_id, title, body, tags) VALUES (?,?,?,?)", arguments: [
            noteId, bigramTokenize(title).joined(separator: " "), bigramTokenize(body).joined(separator: " "),
            bigramTokenize(tags).joined(separator: " "),
        ])
    }

    static func updateFTSBody(_ db: Database, noteId: String, body: String) throws {
        try db.execute(sql: "UPDATE notes_fts SET body=? WHERE note_id=?", arguments: [bigramTokenize(body).joined(separator: " "), noteId])
    }

    /// 搜索前对账（search.rs:267-303）：删掉无主行，补上缺的行。
    static func reconcile(_ store: Store) throws {
        try store.db.write { db in
            let orphan = try String.fetchAll(db, sql: "SELECT f.note_id FROM notes_fts f LEFT JOIN notes n ON n.NoteId=f.note_id WHERE n.NoteId IS NULL")
            for id in orphan { try db.execute(sql: "DELETE FROM notes_fts WHERE note_id=?", arguments: [id]) }
            let missing = try Row.fetchAll(db, sql: """
                SELECT n.NoteId, n.Title, n.Content, n.Tags, n.IsMarkdown<>0 AS IsMd FROM notes n
                LEFT JOIN notes_fts f ON f.note_id=n.NoteId WHERE f.note_id IS NULL
                """)
            for row in missing {
                try Search.updateFTS(db, noteId: row["NoteId"], title: row["Title"],
                                    body: plainText(row["Content"], isMarkdown: row["IsMd"]), tags: row["Tags"])
            }
        }
    }

    struct Hit: Sendable, Hashable {
        let note: Store.NoteMeta
        let score: UInt32
        let excerpt: String
    }

    /// `fts_fetch`（search.rs:21-23）：夹到 100–1000。
    static func fetchLimit(_ limit: Int) -> Int { min(max(limit, 100), 1000) }

    static func search(_ store: Store, query: String, limit: Int) throws -> [Hit] {
        guard !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, limit > 0,
              let expr = ftsExpr(query), let title = titleExpr(query) else { return [] }
        try reconcile(store)
        return try store.db.read { db in
            let ids = try matchIds(db, expr: expr, order: "bm25(notes_fts), f.rowid", limit: fetchLimit(limit))
            // 标题单独满足查询的排最前，标题短的在前（与查询完全一致的最短）；不设上限，名次再靠后也要认出来。
            let titleRank = Dictionary(uniqueKeysWithValues: try matchIds(db, expr: title, order: "length(n.Title), f.rowid", limit: -1).enumerated().map { ($1, $0) })
            let ordered = ids.enumerated()
                .sorted { a, b in
                    let (ra, rb) = (titleRank[a.element] ?? Int.max, titleRank[b.element] ?? Int.max)
                    return ra != rb ? ra < rb : a.offset < b.offset
                }
                .map(\.element)
            let kw = query.lowercased()
            var hits: [Hit] = []
            for id in ordered.prefix(limit) {
                guard let row = try Row.fetchOne(db, sql: "SELECT NoteId, Content, \"Desc\", UpdatedTime, IsTrash, LocalIsDelete, IsDeleted, NotebookId, Title, Tags, IsMarkdown, Star, IsBlog FROM notes WHERE NoteId=?", arguments: [id]),
                      (row["IsTrash"] as Bool) == false, (row["LocalIsDelete"] as Bool) == false, (row["IsDeleted"] as Bool) == false else { continue }
                let meta = Store.noteMeta(row)
                let content: String = row["Content"]
                hits.append(Hit(note: meta, score: hitScore(meta: meta, content: content, keyword: kw), excerpt: excerpt(content: content, desc: meta.desc, keyword: kw)))
            }
            return hits
        }
    }

    /// 匹配 `expr` 的在线笔记 id（search.rs `fts_candidates`）；`limit` 为负不设上限。
    private static func matchIds(_ db: Database, expr: String, order: String, limit: Int) throws -> [String] {
        try String.fetchAll(db, sql: """
            SELECT f.note_id FROM notes_fts f
            JOIN notes n ON n.NoteId = f.note_id
            WHERE notes_fts MATCH ?
              AND n.IsTrash=0 AND n.LocalIsDelete=0 AND n.IsDeleted=0
            ORDER BY \(order) LIMIT ?
            """, arguments: [expr, limit])
    }

    /// `hit_score`（lib.rs:1429-1437）：标题 3、标签 2、正文 1。
    static func hitScore(meta: Store.NoteMeta, content: String, keyword: String) -> UInt32 {
        var score: UInt32 = 0
        if meta.title.lowercased().contains(keyword) { score += 3 }
        if meta.tags.contains(where: { $0.lowercased().contains(keyword) }) { score += 2 }
        if content.lowercased().contains(keyword) { score += 1 }
        return score
    }

    /// `excerpt`（lib.rs:1442-1474）：以 UTF-16 计量，命中前 30、命中后关键词长度 + 50。
    static func excerpt(content: String, desc: String, keyword: String) -> String {
        let units = Array(content.utf16)
        let kw = Array(keyword.utf16)
        let lowered = content.lowercased()
        if let range = lowered.range(of: keyword), !keyword.isEmpty {
            let i = lowered.utf16.distance(from: lowered.utf16.startIndex, to: range.lowerBound)
            let start = max(0, i - 30)
            let end = min(units.count, i + kw.count + 50)
            var slice = String(decoding: units[start..<end], as: UTF16.self).replacingOccurrences(of: "\n", with: " ")
            if start > 0 { slice = "..." + slice }
            if end < units.count { slice += "..." }
            return slice
        }
        let source = desc.isEmpty ? (content.isEmpty ? "" : content) : desc
        return String(decoding: Array(source.utf16).prefix(80), as: UTF16.self)
    }
}
