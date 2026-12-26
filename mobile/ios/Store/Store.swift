import Foundation
import GRDB

/// 本地笔记库：表名、列名、SQL 与 `leanote-core` 逐字一致（ADR-0017 第 6 条），
/// 因此 TestFlight 原地升级时可以直接打开 Rust 版留下的 `leanote.db`。
/// 移植来源见 `.scratch/ios-swift/core-port-spec.md`。
final class Store: Sendable {
    /// 与 `leanote-core::app_data_dir()` 相同：`$HOME/Library/Application Support/leanote/leanote.db`
    /// （iOS 沙箱里 HOME 就是容器目录，和 Rust 版落在同一个文件上）。
    static func defaultURL() throws -> URL {
        let base = try FileManager.default.url(
            for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true
        )
        try FileManager.default.createDirectory(at: base.appendingPathComponent("leanote"), withIntermediateDirectories: true)
        return base.appendingPathComponent("leanote").appendingPathComponent("leanote.db")
    }

    let db: DatabaseQueue
    let userId: String

    init(url: URL, userId: String) throws {
        self.userId = userId
        var config = Configuration()
        config.prepareDatabase { db in
            try db.execute(sql: "PRAGMA journal_mode=WAL")
            try db.execute(sql: "PRAGMA synchronous=FULL")
            try db.execute(sql: "PRAGMA foreign_keys=ON")
        }
        db = try DatabaseQueue(path: url.path, configuration: config)
        try db.write { db in
            try db.execute(sql: Self.schema)
            try Self.migrate(db)
        }
    }

    // MARK: - 表结构与迁移（lib.rs:1603-1704, 288-338）

    private static let schema = """
    CREATE TABLE IF NOT EXISTS notebooks (
        NotebookId TEXT PRIMARY KEY,
        UserId TEXT NOT NULL,
        Title TEXT NOT NULL,
        ParentNotebookId TEXT NOT NULL DEFAULT '',
        Seq INTEGER NOT NULL DEFAULT 0,
        Usn INTEGER NOT NULL DEFAULT 0,
        LocalIsNew INTEGER NOT NULL DEFAULT 0,
        IsDirty INTEGER NOT NULL DEFAULT 0,
        LocalIsDelete INTEGER NOT NULL DEFAULT 0,
        CreatedTime INTEGER NOT NULL DEFAULT 0,
        UpdatedTime INTEGER NOT NULL DEFAULT 0,
        ServerNotebookId TEXT DEFAULT NULL
    );
    CREATE TABLE IF NOT EXISTS notes (
        NoteId TEXT PRIMARY KEY,
        UserId TEXT NOT NULL,
        NotebookId TEXT NOT NULL,
        Title TEXT NOT NULL DEFAULT '',
        Content TEXT NOT NULL DEFAULT '',
        "Desc" TEXT NOT NULL DEFAULT '',
        ImgSrc TEXT NOT NULL DEFAULT '',
        Tags TEXT NOT NULL DEFAULT '',
        Abstract TEXT NOT NULL DEFAULT '',
        IsMarkdown INTEGER NOT NULL DEFAULT 1,
        IsTrash INTEGER NOT NULL DEFAULT 0,
        IsDeleted INTEGER NOT NULL DEFAULT 0,
        IsDirty INTEGER NOT NULL DEFAULT 0,
        LocalIsNew INTEGER NOT NULL DEFAULT 0,
        LocalIsDelete INTEGER NOT NULL DEFAULT 0,
        IsBlog INTEGER NOT NULL DEFAULT 0,
        Star INTEGER NOT NULL DEFAULT 0,
        Usn INTEGER NOT NULL DEFAULT 0,
        CreatedTime INTEGER NOT NULL DEFAULT 0,
        UpdatedTime INTEGER NOT NULL DEFAULT 0,
        ServerNoteId TEXT DEFAULT NULL
    );
    CREATE TABLE IF NOT EXISTS tags (
        TagId TEXT PRIMARY KEY,
        UserId TEXT NOT NULL,
        Tag TEXT NOT NULL,
        IsDirty INTEGER NOT NULL DEFAULT 0,
        Count INTEGER NOT NULL DEFAULT 0,
        LocalIsDelete INTEGER NOT NULL DEFAULT 0,
        Usn INTEGER NOT NULL DEFAULT 0,
        CreatedTime INTEGER NOT NULL DEFAULT 0,
        UpdatedTime INTEGER NOT NULL DEFAULT 0,
        UNIQUE(UserId, Tag)
    );
    CREATE TABLE IF NOT EXISTS accounts (
        UserId TEXT PRIMARY KEY,
        Email TEXT NOT NULL DEFAULT '',
        Username TEXT NOT NULL DEFAULT '',
        Host TEXT NOT NULL DEFAULT '',
        Token TEXT NOT NULL DEFAULT '',
        LastSyncUsn INTEGER NOT NULL DEFAULT -1,
        IsActive INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE IF NOT EXISTS sync_conflicts (
        ServerNoteId TEXT PRIMARY KEY,
        LocalNoteId TEXT NOT NULL,
        ServerNote TEXT NOT NULL,
        LocalTitle TEXT NOT NULL,
        LocalContent TEXT NOT NULL,
        ServerContent TEXT NOT NULL,
        CreatedTime INTEGER NOT NULL DEFAULT 0,
        Resolved INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE IF NOT EXISTS note_history (
        HistoryId TEXT PRIMARY KEY,
        NoteId TEXT NOT NULL,
        UserId TEXT NOT NULL,
        Title TEXT NOT NULL DEFAULT '',
        Content TEXT NOT NULL,
        CreatedTime INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE IF NOT EXISTS images (
        LocalId TEXT PRIMARY KEY,
        UserId TEXT NOT NULL,
        ServerId TEXT NOT NULL DEFAULT '',
        FileName TEXT NOT NULL DEFAULT '',
        Mime TEXT NOT NULL DEFAULT '',
        Bytes BLOB NOT NULL,
        Size INTEGER NOT NULL DEFAULT 0,
        CreatedTime INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE IF NOT EXISTS embeddings (
        note_id TEXT PRIMARY KEY,
        content_hash TEXT NOT NULL DEFAULT '',
        updated_at INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE IF NOT EXISTS search_meta (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL DEFAULT ''
    );
    CREATE INDEX IF NOT EXISTS idx_images_server ON images(ServerId);
    CREATE INDEX IF NOT EXISTS idx_notes_updated ON notes(UpdatedTime DESC);
    CREATE INDEX IF NOT EXISTS idx_notes_notebook ON notes(NotebookId);
    CREATE INDEX IF NOT EXISTS idx_notebooks_user_title ON notebooks(UserId, Title);
    CREATE INDEX IF NOT EXISTS idx_note_history_note ON note_history(NoteId, CreatedTime DESC);
    """

    /// 与 Rust 侧相同的 `user_version` 0→3 步骤；已到位的库每步都是空操作。
    private static func migrate(_ db: Database) throws {
        let version = try Int32.fetchOne(db, sql: "PRAGMA user_version") ?? 0
        if version < 1 {
            let rows = try Row.fetchAll(db, sql: "SELECT NoteId, Tags FROM notes WHERE Tags LIKE '[%'")
            for row in rows {
                let id: String = row["NoteId"]
                let tags: String = row["Tags"]
                if let list = try? JSONDecoder().decode([String].self, from: Data(tags.utf8)) {
                    try db.execute(sql: "UPDATE notes SET Tags=? WHERE NoteId=?", arguments: [list.joined(separator: ","), id])
                }
            }
            try db.execute(sql: "PRAGMA user_version=1")
        }
        if version < 2 { try db.execute(sql: "PRAGMA user_version=2") }
        if version < 3 {
            try db.execute(sql: "CREATE VIRTUAL TABLE IF NOT EXISTS notes_fts USING fts5(note_id UNINDEXED, title, body, tags)")
            let rows = try Row.fetchAll(db, sql: "SELECT NoteId, Title, Content, Tags, IsMarkdown<>0 AS IsMd FROM notes")
            for row in rows {
                try Search.updateFTS(db, noteId: row["NoteId"], title: row["Title"], body: Search.plainText(row["Content"], isMarkdown: row["IsMd"]), tags: row["Tags"])
            }
            try db.execute(sql: "PRAGMA user_version=3")
        }
    }

    // MARK: - 账户（sync.rs:1632-1656, 1864-1882）

    struct Account: Sendable, Hashable {
        let userId: String
        let email: String
        let username: String
        let host: String
    }

    /// Rust 版把 token 明文写进 `accounts.Token`；Swift 版 token 只进 Keychain，
    /// 首次打开旧库时把那一列迁走（ADR-0017 第 5、6 条）。
    static func activeAccount(at url: URL) throws -> (account: Account, plaintextToken: String)? {
        var config = Configuration()
        config.readonly = true
        guard FileManager.default.fileExists(atPath: url.path), let queue = try? DatabaseQueue(path: url.path, configuration: config) else { return nil }
        return try queue.read { db in
            guard let row = try Row.fetchOne(db, sql: "SELECT UserId, Email, Username, Host, Token FROM accounts WHERE IsActive=1") else { return nil }
            let account = Account(userId: row["UserId"], email: row["Email"], username: row["Username"], host: row["Host"])
            let token: String = row["Token"]
            return (account, token)
        }
    }

    /// 登录成功后的账户 upsert；`Token` 列留空，真 token 在 Keychain。
    func upsertAccount(_ account: Account) throws {
        try db.write { db in
            try db.execute(sql: "UPDATE accounts SET IsActive=0 WHERE UserId<>?", arguments: [account.userId])
            try db.execute(sql: """
                INSERT INTO accounts (UserId, Email, Username, Host, Token, IsActive, LastSyncUsn)
                VALUES (?,?,?,?,?,1,-1)
                ON CONFLICT(UserId) DO UPDATE SET
                    Email=excluded.Email, Username=excluded.Username, Host=excluded.Host,
                    Token=excluded.Token, IsActive=1
                """, arguments: [account.userId, account.email, account.username, account.host, ""])
        }
    }

    func account(userId: String) throws -> Account? {
        try db.read { db in
            try Row.fetchOne(db, sql: "SELECT UserId, Email, Username, Host FROM accounts WHERE UserId=?", arguments: [userId]).map {
                Account(userId: $0["UserId"], email: $0["Email"], username: $0["Username"], host: $0["Host"])
            }
        }
    }

    /// 清掉旧库里遗留的明文 token。
    func blankPlaintextToken() throws {
        try db.write { db in
            try db.execute(sql: "UPDATE accounts SET Token='' WHERE IsActive=1 AND Token<>''")
        }
    }

    /// 登出：删掉本地笔记库与缓存，只留账户行（token 已在 Keychain 里删掉）。
    func wipe() throws {
        try db.write { db in
            for table in ["notebooks", "notes", "tags", "note_history", "sync_conflicts", "images"] {
                try db.execute(sql: "DELETE FROM \(table)")
            }
            try db.execute(sql: "DELETE FROM notes_fts")
            try db.execute(sql: "UPDATE accounts SET IsActive=0, LastSyncUsn=-1")
        }
    }

    func lastSyncUsn() throws -> Int64 {
        try db.read { db in
            try Int64.fetchOne(db, sql: "SELECT LastSyncUsn FROM accounts WHERE IsActive=1") ?? -1
        }
    }

    func setLastSyncUsn(_ usn: Int64) throws {
        try db.write { db in
            try db.execute(sql: "UPDATE accounts SET LastSyncUsn=? WHERE IsActive=1", arguments: [usn])
        }
    }

    // MARK: - 同步 upsert（sync.rs:1666-1803）

    /// 一批笔记本行，单事务；返回受影响行数。
    func applySyncNotebooks(_ rows: [NotebookRow]) throws {
        try db.write { db in
            for row in rows {
                if row.isDeleted {
                    try db.execute(sql: "DELETE FROM notebooks WHERE ServerNotebookId=?", arguments: [row.notebookId])
                } else {
                    try db.execute(sql: """
                        INSERT INTO notebooks (NotebookId, UserId, Title, ParentNotebookId, Seq, Usn,
                            LocalIsNew, IsDirty, LocalIsDelete, ServerNotebookId, CreatedTime, UpdatedTime)
                         VALUES (?,?,?,?,?,?,0,0,0,?,?,?)
                         ON CONFLICT(NotebookId) DO UPDATE SET
                            Title=excluded.Title, ParentNotebookId=excluded.ParentNotebookId,
                            Seq=excluded.Seq, Usn=excluded.Usn, IsDirty=0, LocalIsNew=0,
                            LocalIsDelete=0, ServerNotebookId=excluded.ServerNotebookId,
                            UpdatedTime=excluded.UpdatedTime
                        """, arguments: [row.notebookId, userId, row.title, row.parentNotebookId, row.seq, row.usn,
                                         row.notebookId, row.createdTime, row.updatedTime])
                }
            }
        }
    }

    /// 一批笔记行（全量语义：正文清空，等 content 阶段回填），单事务。
    func applySyncNotes(_ rows: [NoteRow]) throws {
        try db.write { db in
            for row in rows {
                if row.isDeleted {
                    try db.execute(sql: "DELETE FROM notes_fts WHERE note_id=?", arguments: [row.noteId])
                    try db.execute(sql: "DELETE FROM notes WHERE ServerNoteId=?", arguments: [row.noteId])
                } else {
                    try db.execute(sql: """
                        INSERT INTO notes (NoteId, UserId, NotebookId, Title, Content, "Desc", ImgSrc,
                            Tags, Abstract, IsMarkdown, IsTrash, IsDeleted, IsDirty, LocalIsNew,
                            LocalIsDelete, IsBlog, Star, Usn, CreatedTime, UpdatedTime, ServerNoteId)
                         VALUES (?,?,?,?,'','','',?,'',?,?,0,0,0,0,?,0,?,?,?,?)
                         ON CONFLICT(NoteId) DO UPDATE SET
                            NotebookId=excluded.NotebookId, Title=excluded.Title, Tags=excluded.Tags,
                            IsMarkdown=excluded.IsMarkdown, IsTrash=excluded.IsTrash,
                            IsBlog=excluded.IsBlog,
                            Usn=excluded.Usn, IsDirty=0, LocalIsNew=0, LocalIsDelete=0,
                            ServerNoteId=excluded.ServerNoteId, Content='',
                            UpdatedTime=excluded.UpdatedTime
                        """, arguments: [row.noteId, userId, row.notebookId, row.title, row.tagsCSV, row.isMarkdown, row.isTrash,
                                         row.isBlog, row.usn, row.createdTime, row.updatedTime, row.noteId])
                    try Search.updateFTS(db, noteId: row.noteId, title: row.title, body: "", tags: row.tagsCSV)
                }
            }
        }
    }

    /// 增量路径的行级元数据更新（sync.rs:2206-2247）；正文、Desc、Abstract、CreatedTime 不动。
    func applyNoteMetadata(_ row: NoteRow) throws {
        try db.write { db in
            try db.execute(sql: """
                UPDATE notes SET NotebookId=?, Title=?, Tags=?, IsMarkdown=?, IsTrash=?,
                    Usn=?, IsDirty=0, LocalIsNew=0, LocalIsDelete=0, ServerNoteId=?,
                    UpdatedTime=?, IsBlog=?
                 WHERE ServerNoteId=?
                """, arguments: [row.notebookId, row.title, row.tagsRaw, row.isMarkdown, row.isTrash,
                                 row.usn, row.noteId, row.updatedTime, row.isBlog, row.noteId])
        }
    }

    /// 一批标签行，单事务。Rust 侧这里把 usn 传给了 LocalIsDelete、把 now 传给了 Usn（sync.rs:1790 的参数错位）；
    /// Swift 侧按列的本义绑定。移动端的标签列表不走这张表（按 notes.Tags 统计），行为无差异。
    func applySyncTags(_ rows: [TagRow]) throws {
        try db.write { db in
            let now = Int64(Date.now.timeIntervalSince1970 * 1000)
            for row in rows {
                let tagId = Store.newId()
                try db.execute(sql: """
                    INSERT INTO tags (TagId, UserId, Tag, IsDirty, Count, LocalIsDelete, Usn,
                        CreatedTime, UpdatedTime)
                     VALUES (?,?,?,0,1,?,?,?,?)
                     ON CONFLICT(UserId, Tag) DO UPDATE SET
                        Usn=excluded.Usn, IsDirty=0, UpdatedTime=excluded.UpdatedTime
                    """, arguments: [tagId, userId, row.tag, 0, row.usn, now, now])
                if row.isDeleted {
                    try db.execute(sql: "UPDATE tags SET LocalIsDelete=1 WHERE UserId=? AND Tag=?", arguments: [userId, row.tag])
                }
            }
        }
    }

    // MARK: - 正文（sync.rs:1822-1879）

    struct ContentTarget: Sendable, Hashable {
        let serverNoteId: String
        let title: String
        /// 增量修复路径带来的服务器更新时间（毫秒）；为 nil 时不动 UpdatedTime。
        var updatedTime: Int64?
    }

    func notesNeedingContent() throws -> [ContentTarget] {
        try db.read { db in
            try Row.fetchAll(db, sql: "SELECT ServerNoteId, Title FROM notes WHERE ServerNoteId IS NOT NULL AND Content='' AND LocalIsDelete=0").map {
                ContentTarget(serverNoteId: $0["ServerNoteId"], title: $0["Title"], updatedTime: nil)
            }
        }
    }

    func setNoteContent(serverNoteId: String, content: String, updatedTime: Int64?) throws {
        let plain = Search.plainDesc(content)
        let abstract = String(content.unicodeScalars.prefix(500).map(Character.init))
        try db.write { db in
            if let updatedTime {
                try db.execute(sql: "UPDATE notes SET Content=?, \"Desc\"=?, Abstract=?, UpdatedTime=? WHERE ServerNoteId=?",
                               arguments: [content, plain, abstract, updatedTime, serverNoteId])
            } else {
                try db.execute(sql: "UPDATE notes SET Content=?, \"Desc\"=?, Abstract=? WHERE ServerNoteId=?",
                               arguments: [content, plain, abstract, serverNoteId])
            }
            try Search.updateFTSBody(db, noteId: serverNoteId, body: Search.plainText(content, isMarkdown: true))
        }
    }

    // MARK: - 只读查询

    struct NoteMeta: Sendable, Hashable, Identifiable {
        let noteId: String
        let notebookId: String
        let title: String
        let desc: String
        let tags: [String]
        let isMarkdown: Bool
        let isTrash: Bool
        let star: Bool
        let isBlog: Bool
        let updatedTime: Int64

        var id: String { noteId }
    }

    static let notesMetaLive = """
    SELECT NoteId, NotebookId, Title, "Desc", Tags, IsMarkdown, IsTrash, Star, IsBlog, UpdatedTime
     FROM notes WHERE IsTrash=0 AND LocalIsDelete=0 AND IsDeleted=0
    """

    func recentNotes(limit: Int = 20) throws -> [NoteMeta] {
        try db.read { db in
            try Row.fetchAll(db, sql: "\(Store.notesMetaLive) ORDER BY UpdatedTime DESC, rowid ASC LIMIT ?",
                             arguments: [max(1, limit)]).map(Store.noteMeta)
        }
    }

    static func noteMeta(_ row: Row) -> NoteMeta {
        let tags: String = row["Tags"]
        return NoteMeta(noteId: row["NoteId"], notebookId: row["NotebookId"], title: row["Title"], desc: row["Desc"],
                        tags: tags.isEmpty ? [] : tags.split(separator: ",", omittingEmptySubsequences: false).map(String.init),
                        isMarkdown: row["IsMarkdown"], isTrash: row["IsTrash"], star: row["Star"], isBlog: row["IsBlog"],
                        updatedTime: row["UpdatedTime"])
    }

    // MARK: - 浏览查询（lib.rs:392-470, 631-654；nav.rs:23-73）

    struct NotebookNode: Sendable, Hashable, Identifiable {
        let id: String
        let title: String
        let parent: String
        let seq: Int64
        let depth: Int
        /// 含子孙笔记本的合计篇数。
        let count: Int
    }

    /// 笔记本树：父先子后按 Seq，孤儿不显示（桌面语义，回归 mobile issue 15）；每行带子树合计篇数。
    func notebookTree() throws -> [NotebookNode] {
        let rows: [(id: String, title: String, parent: String, seq: Int64)] = try db.read { db in
            try Row.fetchAll(db, sql: "SELECT NotebookId, Title, ParentNotebookId, Seq FROM notebooks WHERE LocalIsDelete=0 ORDER BY Seq, rowid").map {
                (id: $0["NotebookId"], title: $0["Title"], parent: $0["ParentNotebookId"], seq: $0["Seq"])
            }
        }
        let counts = try subtreeNoteCounts()
        return Self.notebookNodes(rows.map { ($0.id, $0.title, $0.parent, $0.seq) }, counts: counts)
    }

    /// 纯函数版（可单测）：`(id, title, parent, seq)` → 父先子后、按 Seq 稳定排序、跳过孤儿。
    static func notebookNodes(_ input: [(id: String, title: String, parent: String, seq: Int64)], counts: [String: Int]) -> [NotebookNode] {
        var kids: [String: [(id: String, title: String, parent: String, seq: Int64)]] = [:]
        var roots: [(id: String, title: String, parent: String, seq: Int64)] = []
        for node in input {
            if node.parent.isEmpty { roots.append(node) } else { kids[node.parent, default: []].append(node) }
        }
        roots.sort { $0.seq < $1.seq }
        for key in kids.keys { kids[key]?.sort { $0.seq < $1.seq } }
        var out: [NotebookNode] = []
        func walk(_ node: (id: String, title: String, parent: String, seq: Int64), depth: Int) {
            out.append(NotebookNode(id: node.id, title: node.title, parent: node.parent, seq: node.seq, depth: depth, count: counts[node.id] ?? 0))
            for child in kids[node.id] ?? [] { walk(child, depth: depth + 1) }
        }
        for root in roots { walk(root, depth: 0) }
        return out
    }

    /// 每个笔记本的直接笔记数 + 全部子孙的直接笔记数（递归 CTE）。
    func subtreeNoteCounts() throws -> [String: Int] {
        try db.read { db in
            var result: [String: Int] = [:]
            let rows = try Row.fetchAll(db, sql: """
                WITH RECURSIVE sub(root, id) AS (
                    SELECT NotebookId, NotebookId FROM notebooks
                    UNION ALL
                    SELECT sub.root, n.NotebookId FROM notebooks n JOIN sub ON n.ParentNotebookId = sub.id
                )
                SELECT sub.root AS NotebookId, COUNT(notes.NoteId) AS C
                FROM sub LEFT JOIN notes ON notes.NotebookId = sub.id
                  AND notes.IsTrash=0 AND notes.LocalIsDelete=0 AND notes.IsDeleted=0
                GROUP BY sub.root
                """)
            for row in rows { result[row["NotebookId"]] = row["C"] }
            return result
        }
    }

    func notes(notebookId: String) throws -> [NoteMeta] {
        try db.read { db in
            try Row.fetchAll(db, sql: "\(Store.notesMetaLive) AND NotebookId=? ORDER BY UpdatedTime DESC, rowid ASC", arguments: [notebookId]).map(Store.noteMeta)
        }
    }

    func notes(tag: String) throws -> [NoteMeta] {
        try db.read { db in
            try Row.fetchAll(db, sql: "\(Store.notesMetaLive) AND (',' || Tags || ',') LIKE ? ORDER BY UpdatedTime DESC, rowid ASC", arguments: ["%,\(tag),%"]).map(Store.noteMeta)
        }
    }

    struct TagCount: Sendable, Hashable, Identifiable {
        let tag: String
        let count: Int
        var id: String { tag }
    }

    /// 标签与篇数（lib.rs:479-483 的统计口径），按篇数降序、同篇数按名称。
    func tagCounts() throws -> [TagCount] {
        try db.read { db in
            try Row.fetchAll(db, sql: """
                SELECT tag, COUNT(*) AS C FROM (
                     SELECT DISTINCT NoteId, trim(value) AS tag
                     FROM notes, json_each('["' || replace(Tags, ',', '","') || '"]')
                     WHERE IsTrash=0 AND LocalIsDelete=0 AND IsDeleted=0 AND Tags != ''
                 ) GROUP BY tag
                """).map { TagCount(tag: $0["tag"], count: $0["C"]) }
        }
        .sorted { $0.count != $1.count ? $0.count > $1.count : $0.tag < $1.tag }
    }

    func notebookTitles() throws -> [String: String] {
        try db.read { db in
            var out: [String: String] = [:]
            for row in try Row.fetchAll(db, sql: "SELECT NotebookId, Title FROM notebooks WHERE LocalIsDelete=0") { out[row["NotebookId"]] = row["Title"] }
            return out
        }
    }

    func notebookPath(id: String) throws -> [String] {
        var path: [String] = []
        var cursor: String? = id
        try db.read { db in
            while let current = cursor, let row = try Row.fetchOne(db, sql: "SELECT Title, ParentNotebookId FROM notebooks WHERE NotebookId=?", arguments: [current]) {
                path.insert(row["Title"], at: 0)
                let parent: String = row["ParentNotebookId"]
                cursor = parent.isEmpty ? nil : parent
            }
        }
        return path
    }

    struct FullNote: Sendable, Hashable, Identifiable {
        let meta: NoteMeta
        let content: String
        let notebookTitle: String
        var id: String { meta.noteId }
    }

    func fullNote(id: String) throws -> FullNote? {
        try db.read { db in
            try Row.fetchOne(db, sql: """
                SELECT n.NoteId, n.NotebookId, n.Title, n."Desc", n.Tags, n.IsMarkdown, n.IsTrash, n.Star, n.IsBlog, n.UpdatedTime,
                       n.Content, COALESCE(b.Title, '') AS NotebookTitle
                FROM notes n LEFT JOIN notebooks b ON b.NotebookId = n.NotebookId WHERE n.NoteId=?
                """, arguments: [id]).map { row in
                FullNote(meta: Store.noteMeta(row), content: row["Content"], notebookTitle: row["NotebookTitle"])
            }
        }
    }

    // MARK: - 工具

    /// 24 位十六进制 id（lib.rs:24-29 的 `Id::new()`）。
    static func newId() -> String {
        var bytes = [UInt8](repeating: 0, count: 12)
        _ = SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes)
        return bytes.map { String(format: "%02x", $0) }.joined()
    }

    /// `go_now_ms`（sync.rs:698-735）：`YYYY-MM-DDTHH:MM:SS…` 按 UTC 解析成毫秒；不合式则取 `now`。
    static func goNowMs(_ value: String, now: Int64) -> Int64 {
        let s = Array(value.unicodeScalars)
        func digits(_ from: Int, _ count: Int) -> Int? {
            guard s.count >= from + count else { return nil }
            var result = 0
            for i in from..<(from + count) {
                guard (48...57).contains(s[i].value) else { return nil }
                result = result * 10 + Int(s[i].value - 48)
            }
            return result
        }
        guard s.count >= 19, s[10] == "T",
              let year = digits(0, 4), let month = digits(5, 2), let day = digits(8, 2),
              let hour = digits(11, 2), let minute = digits(14, 2), let second = digits(17, 2),
              (1...12).contains(month) else { return now }
        var utc = Calendar(identifier: .gregorian)
        utc.timeZone = TimeZone(secondsFromGMT: 0)!
        guard let date = utc.date(from: DateComponents(year: year, month: month, day: day, hour: hour, minute: minute, second: second)) else { return now }
        return Int64(date.timeIntervalSince1970 * 1000)
    }

    static func nowMs() -> Int64 { Int64(Date.now.timeIntervalSince1970 * 1000) }
}
