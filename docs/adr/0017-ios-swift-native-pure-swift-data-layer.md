# ADR-0017: iOS 端改为 Swift 原生实现，数据层不链 Rust

- 状态：Accepted（2026-12-15，grill 会话裁决）
- 关联：取代 ADR-0013 在 iOS 上的部分（Android 继续走 gpui-mobile 单栈）；GLOSSARY「移动端」「移动端导航」「悬浮玻璃导航」「玻璃模态」「滚动水波」

## 背景

ADR-0013 选定 gpui-mobile 单栈后，iOS 上撞到平台层上限：issue 20 证实 gpui-pre 0.3.9 无 backdrop blur，玻璃只能用半透明近似；IME 组合输入缺口锁死编辑；无 accessibility。用户要求 iOS 端改为 Swift 原生实现，并参考 Alma iOS 的悬浮玻璃导航、iOS 26 Liquid Glass 与阅读屏滚动水波——三者都依赖系统能力，GPUI 自绘拿不到。

备选路线：SwiftUI + `leanote-core` 过 FFI（ADR-0013 当年视为「双端双栈」而否决）。

## 决策

1. **iOS 端 = 纯 Swift（SwiftUI），不链 Rust。** URLSession 直打只读拉取所需的 6 个端点（`auth/login`、`user/getSyncState`、`notebook|note|tag/getSync*`、`note/getNoteContent`、`file/getImage`）+ SQLite + FTS5 bigram（移植 `leanote-core/src/search.rs`）+ HTML→Markdown（Demark，见第 7 条）。依据：只读拉取面很小；iOS 静态库 debug 2.0 GB / 模拟器 release 250 MB 与 cargo 前置构建随之退出 Xcode 构建链；语料 1046 篇中只有 Mermaid 1 篇、LaTeX 7 篇依赖 Rust 专属渲染，不值得为它们背整套 FFI。
2. **范围不变**：ADR-0013 §2 的只读裁剪清单照旧——只拉不推，桌面仍是唯一写端，无冲突面。
3. **最低 iOS 26.0，仅 iPhone。** Liquid Glass API 无条件可用，不写可用性分支；放弃 iOS 16–25。
4. **就地改造 `mobile/ios`**：XcodeGen、bundle id `site.stanzhai.leanote.mobile`、Team、图标不变，TestFlight 原地升级。Rust 移动端实现（`leanote-mobile` 与 Android 宿主）保留给 Android；Swift 版过验收后删除 `leanote-mobile` 内的 iOS 专属代码（`leanote_ios_*` FFI、objc2 依赖、`Embedding.h`）与 CI 的 `cargo check --target aarch64-apple-ios`。
5. **分发与凭据**：维持 TestFlight 自用、不上架；token 升级为 Keychain，密码不落盘（取代 ADR-0013 §6 的「沙箱明文」）。
6. **本地库表结构照搬 `leanote-core`**（`notebooks`/`notes`/`tags`/`accounts` + FTS5 `notes_fts`，bigram 预处理移植 `search.rs`，不含向量索引），因此 TestFlight 原地升级时直接复用 Rust 版留下的库：token 迁入 Keychain，后续走增量同步；库版本无法识别时放弃旧库改走全量同步。图片不走同步期字节预取，改为阅读时带 token 按需加载 + 磁盘缓存。
7. **Markdown 引擎用 Textual 0.5.0**（SwiftUI `Text` 管线，原生文本选择与公式）；富文本 HTML→Markdown 用 Demark（JavaScriptCore 引擎，无 WebView）。任务列表复选框预处理为 ☐/☑；全量同步的内容拉取由串行改为 6 路并发。
8. **滚动水波 = 阅读屏可视区域整体的折射动效**（Metal `layerEffect` 作用于视口，把正文与背景当作水面倒影；滚动速度驱动振幅，静止时关闭滤镜层以保住文本选择）。放弃过两个方案：只动背景的柔光束（Alma iOS 实为消息旁的常驻工作指示，不是用户要的）、逐块施加（长笔记纹理无界）。模拟器跑不了拼接 shader，只能在真机验收。

## 后果

- 同步与搜索语义从此有两份实现（Rust `leanote-core` 与 Swift），靠 `fake-server` 契约测试与共享 fixture 对齐；协议或语义变更须双改。
- Mermaid 在 iOS 端降级为代码块 + 一行提示（显式缺口）；LaTeX 走原生渲染；任务列表复选框需预处理（Foundation 的 Markdown 解析器不识别）。
- 本机模拟器（Xcode 27.2，iOS 26.2 / 27.2 运行时）无法运行 Metal 拼接 shader，滚动水波只能在真机验收。
- ADR-0013 §1、§5 在 iOS 上作废；§2–§4、§7 继续适用于 Android，§6 的凭据做法在 iOS 上被本 ADR 取代。
- 没看过的图片离线不可见（按需加载的代价）；Textual 未到 1.0，API 变更需跟进。
- 滚动期间滤镜层开启时，Textual 的 UIKit 文本选择层可能不显示（Apple 文档：UIKit 支撑的视图可能不进滤镜层）；静止时滤镜关闭，选择照常。开关切换处是否闪烁须真机确认。
