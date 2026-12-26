import SwiftUI

/// 笔记本下钻页：「子笔记本」+「笔记」（只含直接笔记）。标题胶囊显示笔记本名 + 父路径。
struct NotebookView: View {
    let notebookId: String

    @Environment(AppModel.self) private var model
    @State private var title = ""
    @State private var parentPath: [String] = []
    @State private var children: [Store.NotebookNode] = []
    @State private var notes: [Store.NoteMeta] = []

    var body: some View {
        List {
            if !children.isEmpty {
                Section("子笔记本") {
                    ForEach(children) { node in
                        NavigationLink(value: Route.notebook(node.id)) {
                            HStack {
                                Text(node.title)
                                Spacer()
                                Text(node.count, format: .number).foregroundStyle(.secondary)
                            }
                        }
                    }
                }
            }
            Section("笔记") {
                if notes.isEmpty {
                    Text("这个笔记本还没有笔记").foregroundStyle(.secondary)
                }
                ForEach(notes) { meta in
                    NavigationLink(value: Route.reader(meta.noteId)) {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(meta.title.isEmpty ? String(localized: "无标题") : meta.title).font(.body.weight(.medium)).lineLimit(1)
                            Text(meta.desc).font(.subheadline).foregroundStyle(.secondary).lineLimit(2)
                        }
                    }
                }
            }
        }
        .listStyle(.plain)
        .scrollEdgeEffectStyle(.soft, for: .top)
        .navigationBarTitleDisplayMode(.inline)
        .toolbarBackground(.hidden, for: .navigationBar)
        .toolbar {
            ToolbarItem(placement: .principal) {
                GlassCapsule {
                    VStack(spacing: 0) {
                        Text(title).font(.subheadline.weight(.semibold)).lineLimit(1)
                        if !parentPath.isEmpty {
                            Text(parentPath.joined(separator: " / ")).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                        }
                    }
                }
                .frame(maxWidth: 260)
            }
        }
        .task { reload() }
    }

    private func reload() {
        guard let store = model.store else { return }
        let tree = (try? store.notebookTree()) ?? []
        children = tree.filter { $0.parent == notebookId }
        notes = (try? store.notes(notebookId: notebookId)) ?? []
        parentPath = (try? store.notebookPath(id: notebookId)) ?? []
        if let me = tree.first(where: { $0.id == notebookId }) { title = me.title } else if let last = parentPath.last { title = last }
        if !parentPath.isEmpty { parentPath.removeLast() }
    }
}

/// 标签下钻页：该标签的笔记；标题胶囊显示标签名 + 篇数。
struct TagView: View {
    let tag: String

    @Environment(AppModel.self) private var model
    @State private var notes: [Store.NoteMeta] = []

    var body: some View {
        List {
            if notes.isEmpty {
                Text("这个标签还没有笔记").foregroundStyle(.secondary)
            }
            ForEach(notes) { meta in
                NavigationLink(value: Route.reader(meta.noteId)) {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(meta.title.isEmpty ? String(localized: "无标题") : meta.title).font(.body.weight(.medium)).lineLimit(1)
                        Text(meta.desc).font(.subheadline).foregroundStyle(.secondary).lineLimit(2)
                    }
                }
            }
        }
        .listStyle(.plain)
        .scrollEdgeEffectStyle(.soft, for: .top)
        .navigationBarTitleDisplayMode(.inline)
        .toolbarBackground(.hidden, for: .navigationBar)
        .toolbar {
            ToolbarItem(placement: .principal) {
                GlassCapsule {
                    VStack(spacing: 0) {
                        Text(tag).font(.subheadline.weight(.semibold)).lineLimit(1)
                        Text("\(notes.count) 篇").font(.caption2).foregroundStyle(.secondary)
                    }
                }
                .frame(maxWidth: 260)
            }
        }
        .task {
            notes = (try? model.store?.notes(tag: tag)) ?? []
        }
    }
}
