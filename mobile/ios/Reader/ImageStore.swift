import Foundation
import SwiftUI
import Textual

/// 图片按需加载：`leanote://file/getImage?fileId=…` → 带 token 的服务器 URL；磁盘缓存；外链图片直接拉取。
/// 取代 Rust 端同步期把字节拉进本地库的做法（ADR-0017 第 6 条）。
struct ImageStore: Sendable {
    let host: String
    let token: String
    let directory: URL
    let session: URLSession

    nonisolated(unsafe) static let sharedMemory = NSCache<NSString, UIImage>()

    init(host: String, token: String, directory: URL? = nil, session: URLSession = .shared) {
        self.host = host
        self.token = token
        self.directory = directory ?? FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("leanote-images", isDirectory: true)
        self.session = session
        try? FileManager.default.createDirectory(at: self.directory, withIntermediateDirectories: true)
    }

    /// 笔记内容里的图片引用 → 可请求的 URL；非图片引用返回 nil。
    static func imageURL(for url: URL, host: String, token: String) -> URL? {
        guard let components = URLComponents(url: url, resolvingAgainstBaseURL: false) else { return nil }
        if url.scheme == "leanote", let id = components.queryItems?.first(where: { $0.name == "fileId" })?.value {
            var parts = URLComponents(string: "\(host)/api/file/getImage")
            parts?.queryItems = [URLQueryItem(name: "token", value: token), URLQueryItem(name: "fileId", value: id)]
            return parts?.url
        }
        if url.scheme == "http" || url.scheme == "https" { return url }
        return nil
    }

    func imageData(for url: URL) async throws -> Data {
        let key = Self.cacheKey(url)
        if let cached = Self.sharedMemory.object(forKey: key as NSString), let data = cached.pngData() { return data }
        let file = directory.appendingPathComponent(key)
        if let data = try? Data(contentsOf: file) {
            if let image = UIImage(data: data) { Self.sharedMemory.setObject(image, forKey: key as NSString) }
            return data
        }
        let (data, response) = try await session.data(from: url)
        guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode), UIImage(data: data) != nil else {
            throw SyncError.api("image \(url.lastPathComponent)")
        }
        try? data.write(to: file, options: .atomic)
        return data
    }

    static func cacheKey(_ url: URL) -> String {
        // 文件名安全：对整段 URL 做稳定散列
        var hash: UInt64 = 0xcbf29ce484222325
        for byte in url.absoluteString.utf8 { hash = (hash ^ UInt64(byte)) &* 0x100000001b3 }
        return String(format: "%016llx.img", hash)
    }

    /// 「缓存占用」一栏的显示值。
    func cacheSizeDescription() -> String {
        let files = (try? FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: [.fileSizeKey])) ?? []
        let bytes = files.reduce(Int64(0)) { sum, url in
            sum + Int64((try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0)
        }
        return ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file)
    }

    func clearCache() {
        try? FileManager.default.removeItem(at: directory)
        Self.sharedMemory.removeAllObjects()
    }
}

/// Textual 的图片附件：带点击回调（进全屏查看器）。
struct NoteImageAttachment: Attachment {
    let image: UIImage
    let text: String
    let onTap: @MainActor @Sendable (Image) -> Void

    var description: String { text }

    static func == (lhs: NoteImageAttachment, rhs: NoteImageAttachment) -> Bool {
        lhs.image == rhs.image && lhs.text == rhs.text
    }

    func hash(into hasher: inout Hasher) {
        hasher.combine(image)
        hasher.combine(text)
    }

    var body: some View {
        Image(uiImage: image)
            .resizable()
            .scaledToFit()
            .onTapGesture { onTap(Image(uiImage: image)) }
            .accessibilityLabel(text.isEmpty ? String(localized: "图片") : text)
    }

    func sizeThatFits(_ proposal: ProposedViewSize, in environment: TextEnvironmentValues) -> CGSize {
        let size = image.size
        guard size.height > 0 else { return .zero }
        let width = min(proposal.width ?? size.width, size.width)
        return CGSize(width: width, height: width * size.height / size.width)
    }
}

struct NoteImageLoader: AttachmentLoader {
    let store: ImageStore
    let onTap: @MainActor @Sendable (Image) -> Void

    func attachment(for url: URL, text: String, environment: ColorEnvironmentValues) async throws -> some Attachment {
        guard let fetch = ImageStore.imageURL(for: url, host: store.host, token: store.token) else {
            throw SyncError.api("unsupported image \(url.absoluteString)")
        }
        let data = try await store.imageData(for: fetch)
        guard let ui = UIImage(data: data) else { throw SyncError.api("bad image data") }
        return NoteImageAttachment(image: ui, text: text, onTap: onTap)
    }
}
