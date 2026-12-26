# iOS 端 Swift 原生重写 spec

来源：2026-12-15 grill 会话，决策记录见 ADR-0017（取代 ADR-0013 在 iOS 上的部分；Android 仍走 gpui-mobile）。GLOSSARY「移动端」「移动端导航」「悬浮玻璃导航」「玻璃模态」「滚动水波」。Android 的规格仍以 `.scratch/mobile/spec.md` 为准。

## 范围

- 栈：Swift 6 / SwiftUI，最低 iOS 26.0，仅 iPhone、仅竖屏。就地改造 `mobile/ios/`（XcodeGen）：bundle id `site.stanzhai.leanote.mobile`、Team、图标不变，TestFlight 原地升级，构建号接续。
- 数据层纯 Swift，不链 Rust：URLSession + GRDB + FTS5 bigram（移植 `crates/leanote-core/src/search.rs`）+ Demark（HTML→Markdown，JavaScriptCore 引擎，无 WebView）。
- v1 纯阅读：只拉不推，桌面唯一写端，无冲突面。
- Rust 移动端实现与 Android 宿主保留；Swift 版过验收后删除 `crates/leanote-mobile` 内的 iOS 专属代码（`leanote_ios_*` FFI、objc2 依赖、`Embedding.h`）和 CI 的 `cargo check --target aarch64-apple-ios`。
- 第三方依赖仅三个：GRDB、Textual 0.5.0（连带 swiftui-math）、Demark 1.2.2。网络只用 URLSession；图片加载自写磁盘缓存。无分析、无崩溃上报 SDK。
- 分发：TestFlight 自用，不上架。token 入 Keychain，密码不落盘。

## 工程结构

单 app target。目录：`App/`（入口、根导航）、`Sync/`（端点、状态机）、`Store/`（GRDB 表结构、查询、FTS）、`Reader/`（Textual 主题、水波 shader、图片加载、全屏查看器）、`Features/`（主页、笔记本、标签、搜索、阅读屏、登录、设置）、`Resources/`（String Catalog、资源、`Shaders.metal`、启动屏）。String Catalog 简中 + 英文，跟随系统，沿用现移动端措辞。启动屏沿用 logo + 字标。「关于」页列出依赖与许可。

## 行为规格

### 登录与登出

- 登录页：服务器地址、邮箱、密码。非空校验；host 规范化（补 `https://`、去尾部斜杠）；回车按服务器 → 邮箱 → 密码 → 提交跳转。
- 错误映射：`WrongPassword` → 「邮箱或密码错误」；连接失败 → 「无法连接服务器」；token 失效（NOTLOGIN）→ 退回登录页并提示。
- 登出：弹确认；清本地笔记库与缓存，仅保留外观/语言偏好；删 Keychain token。

### 同步

- 触发：启动静默增量；列表真下拉刷新（`.refreshable`）；设置「立即同步」。纯前台，无后台刷新。
- 全量同步（首次登录或「重新全量同步」）：同步屏显示进度（已拉篇数 / 总数）→ 完成摘要（笔记 / 笔记本 / 标签数、耗时）→「开始使用」。失败可重试。内容拉取 6 路并发。
- 增量同步：结果为一条短暂玻璃提示（如「+3 篇」，无变化不提示）；失败也提示；网络失败时标题下出现小胶囊「离线 · 显示本地内容」约 3 秒，随后收进标题副标题。
- 重新全量同步（设置）：确认「本地笔记将被清空并重新下载」后进入同一同步屏。
- 升级复用旧库：表结构与 Rust 版一致，原地升级时直接打开旧库，token 迁入 Keychain，走增量；库版本无法识别则放弃旧库走全量。

### 存储与图片

- SQLite（GRDB），表名与列名照搬 `leanote-core`：`notebooks` / `notes` / `tags` / `accounts` + FTS5 `notes_fts`（bigram 预处理）。不含向量索引。
- 图片：阅读时按需带 token 请求 `file/getImage`，磁盘缓存；不做同步期预取。

### 导航与列表

- 悬浮玻璃导航（见 GLOSSARY）。标题胶囊：主页「Leanote」+ 上次同步时间（同步中「正在同步…」）；下钻页显示笔记本名 + 父路径，或标签名 + 篇数。「⋯」菜单：「设置」「立即同步」。下钻页顶部：返回圆钮、标题胶囊、「⋯」。
- 最近：`RECENT_LIMIT=20`，按今天 / 昨天 / 本周 / 更早分组。
- 笔记本：缩进树，父先子后按 Seq，孤儿不显示（桌面语义）；行右侧显示含子孙的合计篇数（递归查询）；下钻页分「子笔记本」「笔记」两段，笔记只含直接笔记，按更新时间倒序。
- 标签：高频标签 chips + 全部标签列表（名称 + 计数，按计数降序、同计数按名称）。
- 行：标题（空则「无标题」）、笔记本徽章（仅最近视图）、摘要、相对日期。三种列表均有空态。

### 搜索

- 入口：系统 `.searchable`（iOS 26 iPhone 默认底部），结果就地替换当前列表，返回回原列表。
- 行为：本地 FTS5，标题 / 正文 / 标签；标题单独命中的排最前（标题短的在前），其余按 BM25；多词查询按词取交集（含全部词即命中，不限相邻）；250ms 防抖，回车立即搜索并收键盘；上限 50；摘录规则照搬（前 30 字符 / 后关键词 + 50 字符）；命中词高亮；三种空态（空输入 / 无结果 / 本地库为空）；中文组合期间不触发（真机验证，拿不到 marked 状态则接受瞬时闪动）。
- 结果行：标题（高亮）、笔记本徽章、摘录（高亮）、相对日期。

### 阅读屏

- Textual `.gitHub` 预设为底，按 Alma 聊天屏调整：表格 = 圆角描边卡片；代码块 = 圆角卡片 + 左上语言标签 + 右上复制按钮；正文系统字体随 Dynamic Type；代码 SF Mono。用 `VStack`（`LazyVStack` 中不渲染）。
- 公式：`.math` 扩展；独立 `$$…$$` 段落预处理为可渲染写法（第 4 阶段验证，优先 ```` ```math ```` 代码块），不行则降级为代码块 + 提示。
- 任务列表：复选框预处理为 ☐ / ☑。Mermaid：代码块 + 一行提示。富文本（15 篇）：HTML→Markdown 后走同一管线。
- 链接用 SFSafariViewController；图片点击进全屏查看器（双指缩放、保存、分享）。
- 顶部 chrome 常驻：返回圆钮、标题胶囊（笔记本 · 相对时间）、动作胶囊（分享 Markdown 文本）；内容从其下滚过，系统滚动边缘渐隐。
- 文本选择：Textual 原生，静止时始终可用。
- 长按列表行 → 底部预览卡（玻璃模态）：标题、笔记本徽章、日期、正文前约 800 字渲染、按钮「打开」「分享」。

### 滚动水波

- 定义见 GLOSSARY。实现：Metal `layerEffect`（位移 + 轻微明暗闪动）作用于阅读屏的 ScrollView 视口；水面固定在屏幕坐标；2–3 个方向不同的低频波叠加（波长 80–200pt，相速 100–200pt/s）；振幅随滚动速度，位移上限约 10pt，`maxSampleOffset` 约 12pt；起波约 80ms，停止后约 0.5s 衰减；振幅低于阈值时 `isEnabled: false`。
- 「减弱动态效果」开启时禁用；设置里可关。只在阅读屏启用。
- 模拟器无法运行拼接 shader：开发与验收都在真机（iPhone 15 Pro / iOS 27.2.1）。第 5 阶段先跑 `/tmp/leanote-ripple-spike.Zp3Tej` 的 XCUITest 真截屏，确认视口级 `layerEffect` 可渲染、与选择层共存、开关切换无闪烁。

### 设置（玻璃模态 sheet）

账户（登录 / 登出、服务器地址）、外观（跟随系统 / 浅 / 深）、语言（跟随系统 / 中 / 英）、同步（立即同步、重新全量同步、缓存占用）、滚动水波开关、关于。

## 裁剪清单（v1 不做）

编辑、Star、回收站、历史版本、多账户、后台刷新、Mermaid 渲染、主题族 / 主题色 / 界面缩放、iPad、横屏、列表滑动操作、系统 `contextMenu`、底部 Tab 导航。

## 验收

- 功能：ADR-0013 §2 清单逐条真机通过，加上本文新增项。
- 质量：单测、契约测试、XCUITest 冒烟全绿；真机手动清单（水波手感、玻璃、下拉刷新、拼音、VoiceOver 抽查、Dynamic Type 最大档）。
- 性能：已有库时冷启动到列表可交互 < 1.5s；局域网自托管全量同步 1046 篇 < 60s；阅读屏滚动肉眼无卡顿。
- 切换：删除 GPUI 的 iOS 代码与 CI 检查；`.scratch/ios-release/release-ios.sh` 去掉 cargo 步骤；CHANGELOG 加条目；TestFlight 构建号接续。

## 关联事实

- 语料 1046 篇：Markdown 1031 / 富文本 15；代码块 269、图片 113、任务列表 36、表格 12、LaTeX 7、Mermaid 1；最长 98 KB。
- Textual 0.5.0：任务列表不渲染；`StructuredText` 在 `LazyVStack` 中不渲染；独立 `$$…$$` 渲染为原文。
- XcodeGen 的 SPM 依赖要写 `product: Textual`；编译 Metal shader 需 `xcodebuild -downloadComponent MetalToolchain`（本机已装 27.2.47）。
- 真机 devicectl：启动参数前要加 `--`；`drawHierarchy` 截不到 shader 输出，须用 XCUITest 的 `XCUIScreen`。
- `fake-server` 只是库，需加 `[[bin]]` 才能当独立进程（第 1 阶段）。
