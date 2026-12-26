# Issue 03: 列表（最近 / 笔记本树 / 标签）与搜索

Status: done (2026-12-15；中文输入法组合期防抖的真机核对留到 issue 06 的真机清单)

spec：`.scratch/ios-swift/spec.md`「导航与列表」「搜索」。依赖 Issue 02。

## 需求

1. **列表行**：标题（空则「无标题」）、笔记本徽章（仅最近视图）、摘要、相对日期；三种列表都有空态（「还没有笔记」「下拉刷新」）。
2. **最近**：`RECENT_LIMIT=20`，`UpdatedTime` 倒序，按今天 / 昨天 / 本周 / 更早分组，分组头可折叠。
3. **笔记本**：缩进树，父先子后按 `Seq`，孤儿不显示（语义同 `crates/leanote-core/src/nav.rs` 的 `notebook_nodes`）；行右侧显示含子孙的合计篇数（递归 CTE）；下钻页分「子笔记本」「笔记」两段，笔记只含直接笔记（同 `list_notes_filtered_meta`），按更新时间倒序；下钻页标题胶囊显示笔记本名 + 父路径。
4. **标签**：高频标签 chips（前 12）+ 全部标签列表（名称 + 计数，按计数降序、同计数按名称）；点击进入该标签的笔记列表，标题胶囊显示标签名 + 篇数。
5. **下拉刷新**：列表 `.refreshable` 触发增量同步并显示 Issue 02 的结果提示。
6. **标题胶囊与「⋯」**：主页「Leanote」+ 上次同步时间（同步中「正在同步…」）；「⋯」菜单「设置」「立即同步」；下钻页顶部返回圆钮 + 标题胶囊 + 「⋯」。
7. **搜索**：系统 `.searchable`；本地 FTS5（标题 / 正文 / 标签，BM25）；250ms 防抖，回车立即搜索并收键盘；上限 50；摘录规则照搬（前 30 字符 / 后关键词 + 50 字符）；命中词高亮；三种空态（空输入 / 无结果 / 本地库为空）；结果就地替换当前列表，返回回原列表；结果行 = 标题（高亮）+ 笔记本徽章 + 摘录（高亮）+ 相对日期。
8. **中文输入法**：组合期间不触发搜索。真机验证系统搜索栏能否读到 marked 状态；读不到则记录为已知的瞬时闪动，不另造自绘搜索栏。

## 测试

- Swift Testing：bigram / FTS 表达式与 Rust 侧 fixture 对齐；摘录规则；笔记本树排序与孤儿隐藏（回归 `.scratch/mobile/issues/15`）；合计篇数递归查询；搜索上限与排序。

## 验收

- 模拟器（对 `fake-server` 数据）三态列表、下钻、搜索、下拉刷新全部可见；截图留 `## Comments`。
- 真机：笔记本顺序与桌面一致；拼音输入过程中结果不乱跳（或已记录偏差）。

## Comments

### 2026-12-15 完成

- `mobile/ios/build-local.sh test` 全绿：17 项 Swift Testing（新增笔记本树父先子后 / 孤儿隐藏 / 子树合计篇数 / 直接笔记不跨层 / 标签排序 / 搜索上限 50）+ XCUITest 冒烟改走真实数据（登录 → 同步 → 最近 → 笔记本树 → 下钻「Work」见子笔记本「Work / iOS」与直接笔记 → 标签 chips → 标签页 → 阅读屏见正文 → 边缘右滑 → 搜索「并发」命中「Sync plan」）。截图在 `.scratch/ios-swift/screenshots/`。
- 主页、下钻页、阅读屏都改读本地库；`App/SampleData.swift` 已删。路由 `App/Route.swift`：`.reader(noteId)` / `.notebook(id)` / `.tag(name)`。
- 笔记本树的纯函数 `Store.notebookNodes(_:counts:)` 可单测；子树合计篇数用一条递归 CTE（`subtreeNoteCounts`）。
- 搜索：`.searchable` 250ms 防抖、回车立即、上限 50、命中词用 accent 色加粗（`HighlightedText`，按原词大小写不敏感匹配）；三种空态。
- 标签统计沿用 Rust 的 `json_each` 口径（lib.rs:479-483），按篇数降序、同篇数按名称。
- **未做**：系统 `.searchable` 的输入框拿不到 marked-text 状态，组合期间靠 250ms 防抖兜底；是否乱跳要在真机用拼音验证（spec 允许接受瞬时闪动）。
