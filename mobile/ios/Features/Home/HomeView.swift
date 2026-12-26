import SwiftUI

/// 主页：悬浮玻璃导航（GLOSSARY「悬浮玻璃导航」）。
/// 系统导航栏保留但透明（`.searchable` 与边缘右滑都依赖它），标题胶囊与「⋯」放进 toolbar，
/// 分段胶囊紧贴其下，底部系统搜索栏，内容从玻璃下滚过。
struct HomeView: View {
    private enum Section: String, CaseIterable {
        case recent, notebooks, tags

        var title: LocalizedStringKey {
            switch self {
            case .recent: "最近"
            case .notebooks: "笔记本"
            case .tags: "标签"
            }
        }
    }

    @Environment(AppModel.self) private var model
    @State private var section: Section = .recent
    @State private var searchText = ""
    @State private var path: [Route] = []
    @State private var collapsedGroups: Set<String> = []
    @State private var showSettings = false
    @State private var previewId: String?

    // 本地库快照
    @State private var recent: [Store.NoteMeta] = []
    @State private var notebooks: [Store.NotebookNode] = []
    @State private var tags: [Store.TagCount] = []
    @State private var titles: [String: String] = [:]
    @State private var noteCount = 0
    @State private var hits: [Search.Hit] = []
    @State private var searchTask: Task<Void, Never>?

    var body: some View {
        NavigationStack(path: $path) {
            ZStack(alignment: .top) {
                list
                if let notice = model.notice {
                    GlassCapsule {
                        Label(notice.text, systemImage: notice.kind == .offline ? "wifi.slash" : "tray.and.arrow.down")
                            .font(.footnote)
                    }
                    .transition(.move(edge: .top).combined(with: .opacity))
                    .padding(.top, 6)
                }
            }
            .navigationBarTitleDisplayMode(.inline)
            .toolbarBackground(.hidden, for: .navigationBar)
            .toolbar {
                // 分段胶囊占标题位；玻璃由 toolbar 提供，不再自叠一层
                ToolbarItem(placement: .principal) { segment }
                ToolbarItem(placement: .topBarTrailing) {
                    Menu {
                        Button("设置", systemImage: "gear") { showSettings = true }
                        Button("立即同步", systemImage: "arrow.triangle.2.circlepath") { Task { await model.incrementalSync() } }
                    } label: {
                        Label("更多", systemImage: "ellipsis")
                    }
                }
            }
            .searchable(text: $searchText, prompt: "搜索笔记…")
            .onChange(of: searchText) { _, query in scheduleSearch(query) }
            .onSubmit(of: .search) { runSearch(searchText) }
            .sheet(isPresented: $showSettings) { SettingsSheet() }
            .sheet(item: Binding(get: { previewId.map(PreviewTarget.init) }, set: { _ in previewId = nil })) { target in
                NotePreviewSheet(noteId: target.id) { path.append(.reader($0)) }
            }
            .navigationDestination(for: Route.self) { route in
                switch route {
                case .reader(let id): ReaderView(noteId: id)
                case .notebook(let id): NotebookView(notebookId: id)
                case .tag(let tag): TagView(tag: tag)
                }
            }
            .task { reload() }
            .onChange(of: model.isSyncing) { _, syncing in if !syncing { reload() } }
            .onChange(of: model.phase) { _, _ in reload() }
        }
    }

    // MARK: - 数据

    private func reload() {
        guard let store = model.store else { return }
        recent = (try? store.recentNotes()) ?? []
        notebooks = (try? store.notebookTree()) ?? []
        tags = (try? store.tagCounts()) ?? []
        titles = (try? store.notebookTitles()) ?? [:]
        noteCount = (try? store.db.read { try Int.fetchOne($0, sql: "SELECT COUNT(*) FROM notes WHERE IsTrash=0 AND LocalIsDelete=0 AND IsDeleted=0") }) ?? 0
        if !searchText.isEmpty { runSearch(searchText) }
    }

    /// 250ms 防抖；回车立即搜索。
    private func scheduleSearch(_ query: String) {
        searchTask?.cancel()
        searchTask = Task {
            try? await Task.sleep(for: .milliseconds(250))
            guard !Task.isCancelled else { return }
            runSearch(query)
        }
    }

    private func runSearch(_ query: String) {
        guard let store = model.store else { return }
        hits = (try? Search.search(store, query: query, limit: 50)) ?? []
    }

    // MARK: - 列表

    private var isSearching: Bool { !searchText.isEmpty }

    private var list: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                if isSearching {
                    searchResults
                } else {
                    switch section {
                    case .recent: recentGroups
                    case .notebooks: notebookRows
                    case .tags: tagSection
                    }
                }
            }
            .padding(.bottom, 24)
        }
        .scrollEdgeEffectStyle(.soft, for: .top)
        .contentMargins(.top, 12, for: .scrollContent)
        .contentMargins(.bottom, 72, for: .scrollContent)
        .refreshable { await model.incrementalSync() }
    }

    private func open(_ id: String) { path.append(.reader(id)) }

    private var searchResults: some View {
        Group {
            if noteCount == 0 {
                EmptyState(text: "本地还没有笔记，请先同步", systemImage: "tray")
            } else if hits.isEmpty {
                EmptyState(text: "没有匹配的笔记", systemImage: "magnifyingglass")
            } else {
                ForEach(hits, id: \.note.noteId) { hit in
                    NoteListRow(meta: hit.note, notebookTitle: titles[hit.note.notebookId] ?? "", snippet: hit.excerpt, keyword: searchText,
                                onOpen: { open(hit.note.noteId) }, onLongPress: { previewId = hit.note.noteId })
                }
            }
        }
    }

    private var recentGroups: some View {
        Group {
            if recent.isEmpty {
                EmptyState(text: "还没有笔记，下拉刷新试试", systemImage: "tray")
            }
            ForEach(recentGroupsList, id: \.title) { group in
                DisclosureGroup(isExpanded: Binding(
                    get: { !collapsedGroups.contains(group.title) },
                    set: { expanded in
                        if expanded { collapsedGroups.remove(group.title) } else { collapsedGroups.insert(group.title) }
                    }
                )) {
                    ForEach(group.notes) { meta in
                        NoteListRow(meta: meta, notebookTitle: titles[meta.notebookId] ?? "", snippet: meta.desc, keyword: nil,
                                    onOpen: { open(meta.noteId) }, onLongPress: { previewId = meta.noteId })
                    }
                } label: {
                    Text(LocalizedStringKey(group.title))
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(.secondary)
                        .padding(.horizontal, 20)
                        .padding(.top, 14)
                        .padding(.bottom, 4)
                }
            }
        }
    }

    private var recentGroupsList: [(title: String, notes: [Store.NoteMeta])] {
        let calendar = Calendar.current
        let today = calendar.startOfDay(for: .now)
        let yesterday = calendar.date(byAdding: .day, value: -1, to: today)!
        let weekAgo = calendar.date(byAdding: .day, value: -7, to: today)!
        func day(_ meta: Store.NoteMeta) -> Date { Date(timeIntervalSince1970: TimeInterval(meta.updatedTime) / 1000) }
        let buckets: [(String, [Store.NoteMeta])] = [
            ("今天", recent.filter { day($0) >= today }),
            ("昨天", recent.filter { day($0) >= yesterday && day($0) < today }),
            ("本周", recent.filter { day($0) >= weekAgo && day($0) < yesterday }),
            ("更早", recent.filter { day($0) < weekAgo }),
        ]
        return buckets.filter { !$0.1.isEmpty }
    }

    private var notebookRows: some View {
        Group {
            if notebooks.isEmpty {
                EmptyState(text: "还没有笔记本，下拉刷新试试", systemImage: "folder")
            }
            ForEach(notebooks) { node in
                Button {
                    path.append(.notebook(node.id))
                } label: {
                    HStack {
                        Text(node.title).font(.body)
                        Spacer()
                        Text(node.count, format: .number).font(.subheadline).foregroundStyle(.secondary)
                        Image(systemName: "chevron.right").font(.caption.weight(.semibold)).foregroundStyle(.tertiary)
                    }
                    .padding(.leading, 20 + CGFloat(node.depth) * 18)
                    .padding(.trailing, 16)
                    .padding(.vertical, 12)
                    // LazyVStack(.leading) 只给按钮内容宽度，不撑满整行的话空白处点不到
                    .frame(maxWidth: .infinity)
                    .contentShape(.rect)
                    .overlay(alignment: .bottom) { rowSeparator }
                }
                .buttonStyle(.plain)
                .accessibilityLabel("\(node.title)，\(node.count) 篇")
            }
        }
    }

    private var tagSection: some View {
        Group {
            if tags.isEmpty {
                EmptyState(text: "还没有标签，下拉刷新试试", systemImage: "tag")
            }
            ScrollView(.horizontal) {
                HStack(spacing: 8) {
                    ForEach(tags.prefix(12), id: \.tag) { tag in
                        Button { path.append(.tag(tag.tag)) } label: {
                            Text(tag.tag)
                                .font(.subheadline)
                                .padding(.horizontal, 12)
                                .padding(.vertical, 6)
                                .glassEffect(.regular.interactive(), in: .capsule)
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(.horizontal, 20)
                .padding(.vertical, 10)
            }
            .scrollClipDisabled()
            ForEach(tags, id: \.tag) { tag in
                Button { path.append(.tag(tag.tag)) } label: {
                    HStack {
                        Text(tag.tag).font(.body)
                        Spacer()
                        Text(tag.count, format: .number).font(.subheadline).foregroundStyle(.secondary)
                    }
                    .padding(.horizontal, 20)
                    .padding(.vertical, 12)
                    .frame(maxWidth: .infinity)
                    .contentShape(.rect)
                    .overlay(alignment: .bottom) { rowSeparator }
                }
                .buttonStyle(.plain)
            }
        }
    }

    private var rowSeparator: some View {
        Rectangle().fill(.separator.opacity(0.5)).frame(height: 0.5).padding(.leading, 20)
    }

    // MARK: - 分段胶囊

    private var segment: some View {
        HStack(spacing: 2) {
            ForEach(Section.allCases, id: \.self) { candidate in
                Button {
                    withAnimation(.snappy) { section = candidate }
                } label: {
                    Text(candidate.title)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(section == candidate ? .primary : .secondary)
                        .padding(.horizontal, 14)
                        .padding(.vertical, 7)
                        .background {
                            if section == candidate {
                                Capsule().fill(.primary.opacity(0.12))
                            }
                        }
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(section == candidate ? .isSelected : [])
            }
        }
        .padding(3)
        .glassEffect(.regular, in: .capsule)
    }
}

/// 列表行：标题（空则「无标题」）+ 笔记本徽章 + 摘要 + 相对日期；搜索结果里命中词高亮。
private struct PreviewTarget: Identifiable {
    let id: String
}

struct NoteListRow: View {
    let meta: Store.NoteMeta
    let notebookTitle: String
    var snippet: String
    var keyword: String?
    let onOpen: () -> Void
    var onLongPress: (() -> Void)?

    var body: some View {
        Button(action: onOpen) {
            VStack(alignment: .leading, spacing: 5) {
                HStack(alignment: .firstTextBaseline) {
                    HighlightedText(text: meta.title.isEmpty ? String(localized: "无标题") : meta.title, keyword: keyword)
                        .font(.body.weight(.medium))
                        .lineLimit(1)
                    Spacer()
                    Text(Date(timeIntervalSince1970: TimeInterval(meta.updatedTime) / 1000), format: .relative(presentation: .named))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text(notebookTitle).notebookBadge()
                    HighlightedText(text: snippet, keyword: keyword)
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                        .lineLimit(2)
                }
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 10)
            .overlay(alignment: .bottom) {
                Rectangle().fill(.separator.opacity(0.5)).frame(height: 0.5).padding(.leading, 20)
            }
            // 长按要挂在 Button 的 label 上；挂在 Button 外层会被按钮手势吃掉
            .onLongPressGesture(minimumDuration: 0.4) { onLongPress?() }
        }
        .buttonStyle(.plain)
    }
}

/// 命中词高亮：大小写不敏感地加粗着色（中文查询按原词匹配）。
struct HighlightedText: View {
    let text: String
    let keyword: String?

    var body: some View {
        Text(attributed)
    }

    private var attributed: AttributedString {
        var attributed = AttributedString(text)
        guard let keyword, !keyword.isEmpty else { return attributed }
        let lower = text.lowercased()
        let kw = keyword.lowercased()
        var searchStart = lower.startIndex
        while let range = lower.range(of: kw, range: searchStart..<lower.endIndex) {
            if let attrRange = Range(NSRange(range, in: text), in: attributed) {
                attributed[attrRange].foregroundColor = .accentColor
                attributed[attrRange].font = .body.bold()
            }
            searchStart = range.upperBound
        }
        return attributed
    }
}

struct EmptyState: View {
    let text: LocalizedStringKey
    let systemImage: String

    var body: some View {
        VStack(spacing: 10) {
            Image(systemName: systemImage).font(.title2).foregroundStyle(.tertiary)
            Text(text).font(.subheadline).foregroundStyle(.secondary).multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity)
        .padding(.top, 48)
    }
}
