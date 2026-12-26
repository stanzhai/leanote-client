import Foundation

/// 同步端点客户端：URL 构造、请求参数、错误规则逐条移植自 `crates/leanote-core/src/sync.rs`。
/// 字段类型严格（`"IsTrash":"1"` 与 Rust 的 `as_bool` 一样读成 false）。

enum SyncError: Error, Sendable {
    /// 传输层 / 解码 / 本地库错误；Display 为 `unconnected: …`。
    case unconnected(String)
    /// 服务器回了 `Ok:false`、非数组、或非 2xx。
    case api(String)

    var message: String {
        switch self {
        case .unconnected(let e): "unconnected: \(e)"
        case .api(let m): m
        }
    }

    /// 任何响应里的 `NOTLOGIN`（Rust 侧没有专门分支；这里只为「退回登录页」识别它）。
    var isNotLogin: Bool { message.contains("NOTLOGIN") }
}

/// 服务器时间串在解码时已转成毫秒。
struct NotebookRow: Sendable, Hashable {
    let notebookId: String
    let title: String
    let parentNotebookId: String
    let seq: Int64
    let usn: Int64
    let isDeleted: Bool
    let createdTime: Int64
    let updatedTime: Int64
}

struct NoteRow: Sendable, Hashable {
    let noteId: String
    let notebookId: String
    let title: String
    /// 全量路径入库用的 CSV：数组 → 逗号连接；JSON 字符串 → 解析后连接；其他字符串原样。
    let tagsCSV: String
    /// 增量路径 `apply_note_metadata` 用的值：数组 → 逗号连接，字符串原样（不解析 JSON）。
    let tagsRaw: String
    let isMarkdown: Bool
    let isTrash: Bool
    let isBlog: Bool
    let isDeleted: Bool
    let usn: Int64
    let createdTime: Int64
    let updatedTime: Int64
}

struct TagRow: Sendable, Hashable {
    let tag: String
    let usn: Int64
    let isDeleted: Bool
}

struct LoginResult: Sendable, Hashable {
    let userId: String
    let email: String
    let username: String
    let token: String
}

struct ApiClient: Sendable {
    let host: String
    let token: String
    let session: URLSession
    let macAddr: String

    static let maxEntry: Int64 = 200

    init(host: String, token: String, session: URLSession = .shared) {
        self.host = host
        self.token = token
        self.session = session
        self.macAddr = Self.en0MACAddress() ?? "00:00:00:00:00:00"
    }

    /// host 规范化（spec「登录与登出」）：补 `https://`、去尾部斜杠；不合法返回 nil。
    static func normalizeHost(_ input: String) -> String? {
        var host = input.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !host.isEmpty, !host.contains(" ") else { return nil }
        if !host.contains("://") { host = "https://" + host }
        while host.hasSuffix("/") { host.removeLast() }
        guard let url = URL(string: host), let scheme = url.scheme?.lowercased(), ["http", "https"].contains(scheme), url.host != nil else { return nil }
        return host
    }

    // MARK: - 请求

    /// `{host}/api/{path}?token=..&k=v..`（sync.rs:111-121）；查询参数按键名排序，结果稳定。
    private func url(_ path: String, params: [String: String] = [:]) -> URL {
        var all = params
        all["macAddr"] = macAddr
        all["v"] = "ios_arm64"
        let query = all.keys.sorted().map { "\($0)=\(Self.urlencode(all[$0] ?? ""))" }.joined(separator: "&")
        return URL(string: "\(host)/api/\(path)?token=\(Self.urlencode(token))&\(query)")!
    }

    /// `urlencode`（sync.rs:658-671）：非保留字符全部 `%XX` 大写。
    static func urlencode(_ s: String) -> String {
        var out = ""
        for byte in s.utf8 {
            let unreserved = (65...90).contains(byte) || (97...122).contains(byte) || (48...57).contains(byte) || [45, 95, 46, 126].contains(byte)
            out += unreserved ? String(UnicodeScalar(byte)) : String(format: "%%%02X", byte)
        }
        return out
    }

    private func send(_ request: URLRequest) async throws -> Data {
        let data: Data, response: URLResponse
        do {
            (data, response) = try await session.data(for: request)
        } catch {
            throw SyncError.unconnected(error.localizedDescription)
        }
        guard let http = response as? HTTPURLResponse else { throw SyncError.unconnected("no HTTP response") }
        guard (200..<300).contains(http.statusCode) else {
            let body = String(data: data.prefix(500), encoding: .utf8) ?? ""
            throw SyncError.api("\(request.httpMethod ?? "GET") \(request.url?.path ?? ""): HTTP \(http.statusCode); body: \(body)")
        }
        return data
    }

    private func get(_ path: String, params: [String: String] = [:]) async throws -> Data {
        var request = URLRequest(url: url(path, params: params))
        request.timeoutInterval = 60
        return try await send(request)
    }

    /// `ok_or_api`（sync.rs:198-214）：只有对象且 `Ok == false` 才算失败。
    private func object(_ data: Data, path: String) throws -> [String: Any] {
        guard let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return [:] }
        if (object["Ok"] as? Bool) == false {
            throw SyncError.api("\(path): \((object["Msg"] as? String) ?? "")")
        }
        return object
    }

    /// `sync_chunk`（sync.rs:234-257）：响应必须是 JSON 数组。
    private func rows(_ path: String, afterUsn: Int64) async throws -> [[String: Any]] {
        let data = try await get(path, params: ["afterUsn": String(afterUsn), "maxEntry": String(Self.maxEntry)])
        if let rows = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]] { return rows }
        let dict = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        if let dict, (dict["Ok"] as? Bool) == false { throw SyncError.api("\(path): \((dict["Msg"] as? String) ?? "")") }
        throw SyncError.api("expected array from \(path)")
    }

    // MARK: - 端点

    func login(email: String, password: String) async throws -> LoginResult {
        var request = URLRequest(url: URL(string: "\(host)/api/auth/login?token=&macAddr=\(Self.urlencode(macAddr))&v=ios_arm64")!)
        request.httpMethod = "POST"
        request.setValue("application/x-www-form-urlencoded", forHTTPHeaderField: "Content-Type")
        request.httpBody = Data("email=\(Self.urlencode(email))&pwd=\(Self.urlencode(password))".utf8)
        request.timeoutInterval = 60
        let data = try await send(request)
        let object = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] ?? [:]
        guard (object["Ok"] as? Bool) == true else { throw SyncError.api((object["Msg"] as? String) ?? "LoginFailed") }
        return LoginResult(userId: object["UserId"] as? String ?? "", email: object["Email"] as? String ?? "",
                           username: object["Username"] as? String ?? "", token: object["Token"] as? String ?? "")
    }

    func syncState() async throws -> Int64 {
        let dict = try await object(get("user/getSyncState"), path: "user/getSyncState")
        return (dict["LastSyncUsn"] as? NSNumber)?.int64Value ?? 0
    }

    func notebooks(afterUsn: Int64) async throws -> [NotebookRow] {
        try await rows("notebook/getSyncNotebooks", afterUsn: afterUsn).map(Self.notebookRow)
    }

    func notes(afterUsn: Int64) async throws -> [NoteRow] {
        try await rows("note/getSyncNotes", afterUsn: afterUsn).map { Self.noteRow($0, jsonTags: true) }
    }

    func tags(afterUsn: Int64) async throws -> [TagRow] {
        try await rows("tag/getSyncTags", afterUsn: afterUsn).map(Self.tagRow)
    }

    func noteContent(noteId: String) async throws -> String {
        let dict = try await object(get("note/getNoteContent", params: ["noteId": noteId]), path: "note/getNoteContent")
        return Self.normalizeServerContent(dict["Content"] as? String ?? "")
    }

    func image(fileId: String) async throws -> Data {
        try await get("file/getImage", params: ["fileId": fileId])
    }

    // MARK: - 行解码（类型严格，对应 `str_field` / `i64_field` / `bool_field`）

    private static func str(_ o: [String: Any], _ k: String) -> String { o[k] as? String ?? "" }
    private static func int(_ o: [String: Any], _ k: String) -> Int64 { (o[k] as? NSNumber)?.int64Value ?? 0 }
    private static func bool(_ o: [String: Any], _ k: String) -> Bool { o[k] as? Bool ?? false }

    private static func notebookRow(_ o: [String: Any]) -> NotebookRow {
        let now = Store.nowMs()
        return NotebookRow(notebookId: str(o, "NotebookId"), title: str(o, "Title"), parentNotebookId: str(o, "ParentNotebookId"),
                           seq: int(o, "Seq"), usn: int(o, "Usn"), isDeleted: bool(o, "IsDeleted"),
                           createdTime: Store.goNowMs(str(o, "CreatedTime"), now: now), updatedTime: Store.goNowMs(str(o, "UpdatedTime"), now: now))
    }

    private static func noteRow(_ o: [String: Any], jsonTags: Bool) -> NoteRow {
        let now = Store.nowMs()
        var csv: String
        var raw: String
        if let list = o["Tags"] as? [String] {
            csv = list.joined(separator: ",")
            raw = csv
        } else if let s = o["Tags"] as? String {
            raw = s
            csv = (jsonTags ? (try? JSONDecoder().decode([String].self, from: Data(s.utf8))) : nil)?.joined(separator: ",") ?? s
        } else {
            csv = ""
            raw = ""
        }
        return NoteRow(noteId: str(o, "NoteId"), notebookId: str(o, "NotebookId"), title: str(o, "Title"), tagsCSV: csv, tagsRaw: raw,
                       isMarkdown: bool(o, "IsMarkdown"), isTrash: bool(o, "IsTrash"), isBlog: bool(o, "IsBlog"), isDeleted: bool(o, "IsDeleted"),
                       usn: int(o, "Usn"), createdTime: Store.goNowMs(str(o, "CreatedTime"), now: now), updatedTime: Store.goNowMs(str(o, "UpdatedTime"), now: now))
    }

    private static func tagRow(_ o: [String: Any]) -> TagRow {
        TagRow(tag: str(o, "Tag"), usn: int(o, "Usn"), isDeleted: bool(o, "IsDeleted"))
    }

    /// `normalize_server_content`（sync.rs:1000-1032）：`/api/file/getImage?fileId=` 前若是干净的 `http(s)://host`，去掉 scheme 与主机。
    static func normalizeServerContent(_ content: String) -> String {
        let marker = "/api/file/getImage?fileId="
        var out = ""
        var rest = Substring(content)
        while let hit = rest.range(of: marker) {
            let before = rest[..<hit.lowerBound]
            let https = before.range(of: "https://", options: .backwards).map { ($0.lowerBound, 8) }
            let http = before.range(of: "http://", options: .backwards).map { ($0.lowerBound, 7) }
            if let (schemeStart, schemeLength) = [https, http].compactMap({ $0 }).max(by: { $0.0 < $1.0 }) {
                let hostPart = before[before.index(schemeStart, offsetBy: schemeLength)...]
                let clean = !hostPart.isEmpty && !hostPart.contains { "/\"'()".contains($0) || $0.isWhitespace }
                out += clean ? before[..<schemeStart] : before
            } else {
                out += before
            }
            out += marker
            rest = rest[hit.upperBound...]
        }
        return out + rest
    }

    /// en0 的 MAC，小写冒号分隔（sync.rs:614 的语义）；拿不到返回 nil。
    static func en0MACAddress() -> String? {
        let index = if_nametoindex("en0")
        guard index != 0 else { return nil }
        var mib: [Int32] = [CTL_NET, PF_ROUTE, 0, AF_LINK, NET_RT_IFLIST, Int32(index)]
        var length: size_t = 0
        guard sysctl(&mib, u_int(mib.count), nil, &length, nil, 0) == 0, length > 0 else { return nil }
        var buffer = [UInt8](repeating: 0, count: length)
        guard sysctl(&mib, u_int(mib.count), &buffer, &length, nil, 0) == 0 else { return nil }
        var offset = 0
        while offset + MemoryLayout<sockaddr_dl>.size <= Int(length) {
            let sdl = buffer.withUnsafeBytes { $0.loadUnaligned(fromByteOffset: offset, as: sockaddr_dl.self) }
            guard sdl.sdl_len > 0 else { break }
            if sdl.sdl_family == UInt8(AF_LINK), sdl.sdl_type == UInt8(IFT_ETHER), sdl.sdl_alen == 6 {
                let base = offset + MemoryLayout<sockaddr_dl>.offset(of: \.sdl_data)! + Int(sdl.sdl_nlen)
                return buffer[base..<(base + 6)].map { String(format: "%02x", $0) }.joined(separator: ":")
            }
            offset += Int(sdl.sdl_len)
        }
        return nil
    }
}
