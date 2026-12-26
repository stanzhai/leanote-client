# Issue 01: 骨架——XcodeGen 工程、导航外壳、String Catalog、fake-server 可执行

Status: done (2026-12-15)

spec：`.scratch/ios-swift/spec.md`「工程结构」「导航与列表」；ADR-0017。

## 需求

1. 把 `mobile/ios/` 改成 Swift 工程：`project.yml`（XcodeGen）生成单个 app target，Swift 6 语言模式，最低 iOS 26.0，仅 iPhone、仅竖屏；bundle id `site.stanzhai.leanote.mobile`、Team、图标沿用现有值（`PRODUCT_BUNDLE_IDENTIFIER` 写在 target 设置里，不能只写在 `info.properties`）；SPM 依赖 GRDB、Textual（`product: Textual`，`from: 0.5.0`）、Demark（`from: 1.2.2`）。去掉所有 Rust 链接、cargo 构建脚本与 `Embedding.h` 引用。
2. 目录 `App/ Sync/ Store/ Reader/ Features/ Resources/`；`Resources/Shaders.metal` 占位；启动屏沿用 logo + 字标；String Catalog 简中 + 英文（沿用 `crates/leanote-mobile/src/i18n.rs` 的措辞）。
3. 导航外壳外观（先不接数据，用假数据）：无 Tab 栏、无系统导航栏；顶部居中标题胶囊 + 右侧「⋯」玻璃胶囊（系统 `Menu` + `.buttonStyle(.glass)`）；分段胶囊「最近 | 笔记本 | 标签」；底部 `.searchable`（iOS 26 iPhone 默认底部）；列表行从玻璃下滚过；阅读屏 push，顶部返回圆钮 + 标题胶囊 + 动作胶囊。
4. `fake-server` 加 `[[bin]]`（`fake-server/src/main.rs`，端口可用参数指定），作为后续 Swift 契约测试的对端。这是本特性里唯一的 Rust 改动。

## 验收

- `cd mobile/ios && xcodegen generate && xcodebuild -project *.xcodeproj -scheme <scheme> -sdk iphonesimulator -destination 'platform=iOS Simulator,id=BB8758F4-E69A-490C-8FE5-0590A3E6210F' build` 成功。
- 模拟器启动后可见外壳三态（最近 / 笔记本 / 标签）与底部搜索栏；截屏留档在 issue 的 `## Comments`。
- `cargo run -p fake-server -- --port 18080` 起得来，`curl` 能打到 `auth/login`。
- `cargo test -p fake-server` 仍绿。

## Comments

### 2026-12-15 完成

- 模拟器（iPhone 18 Pro / iOS 27.2）构建通过；`mobile/ios/UITests/SmokeUITests.swift` 冒烟通过：三态切换、进入阅读屏、边缘右滑返回、底部搜索栏可见。截图在 `.scratch/ios-swift/screenshots/01–05*.png`。
- `cargo test -p leanote-fakeserver` 4 项通过；`cargo run -p leanote-fakeserver --bin fake-server -- --port 18099` 起得来，错误密码返回 `WrongPassword`，正确密码返回 token。

实现中定下的几件事（后续 issue 直接沿用）：

- **系统导航栏保留但透明**（`.toolbarBackground(.hidden, for: .navigationBar)` + `.navigationBarTitleDisplayMode(.inline)`），标题胶囊、「⋯」、分享钮放进 `toolbar`。原因：隐藏导航栏后 `.searchable` 不显示，边缘右滑返回也失效（第一次冒烟两处都挂）。阅读屏的返回钮用系统自带的，iOS 26 本来就是玻璃圆钮；自绘 leading 项会和系统返回钮并排出现两个。
- **本机网络下拉不动 GitHub 的 SPM 全量 mirror**（GRDB 11 万对象，连接会停在 0）。`mobile/ios/build-local.sh` 用 codeload tarball 造仅含目标 tag 的本地裸仓库（`build/mirrors`，已 gitignore），再通过 `GIT_CONFIG_*` 环境变量做 `insteadOf` 重定向，不动全局 git 配置。首次使用要先删 SwiftPM 的指纹登记：`rm ~/Library/org.swift.swiftpm/security/fingerprints/{demark,grdb.swift,swift-concurrency-extras,swiftui-math,textual}-*.json`，否则报 `does not match previously recorded value`。CI 网络正常，直接 `xcodegen generate && xcodebuild`。
- **`Package.resolved` 的正本在 `mobile/ios/Package.resolved`**（上游真实 revision）。xcodegen 重建工程会丢掉工作区里的那份，镜像构建又会把它改写成镜像 revision，所以脚本在构建后把正本拷回工作区。
- **`Shaders.metal` 只能 `#include <SwiftUI/SwiftUI.h>`**，再写 `#include <metal_stdlib.h>` 会报找不到头文件。
- XcodeGen 的 spec 里 `targets:` 只能出现一次；UI 测试 target 要并进同一个映射，`schemes:` 单独放在顶层。
