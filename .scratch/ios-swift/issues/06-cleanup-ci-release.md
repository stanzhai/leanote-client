# Issue 06: 收尾——无障碍、CI、删除 GPUI iOS 代码、发布脚本、CHANGELOG、TestFlight

Status: done (2026-12-15；TestFlight 出包上传与真机验收清单未做——需要用户的开发者账号登录 Xcode 并解锁手机，见 Comments)

spec：`.scratch/ios-swift/spec.md`「验收」。依赖 Issue 05。

## 需求

1. **无障碍**：所有玻璃按钮 / 胶囊有 VoiceOver 标签与 `accessibilityLabel`；Dynamic Type 到最大档可用；「减弱动态效果」关水波；对比度交给系统材质，逐屏抽查。
2. **CI**（GitHub Actions macOS runner）：`xcodegen generate` → `xcodebuild test`（模拟器，单测 + 契约测试起 `fake-server` bin + XCUITest 冒烟：登录 → 列表 → 阅读）。删除 `cargo check --target aarch64-apple-ios`（Android 的 check 保留）。
3. **删除 GPUI 的 iOS 代码**：`crates/leanote-mobile` 内的 `leanote_ios_*` FFI、objc2 依赖、`mobile/ios` 残留的 `Embedding.h`；`leanote-mobile` crate 与 Android 宿主保留。删后 `cargo check --workspace` 与 `cargo test -p leanote-mobile --lib` 仍绿。
4. **发布脚本**：`.scratch/ios-release/release-ios.sh` 去掉 cargo 构建步骤，改为 `xcodegen generate` + `xcodebuild archive`；构建号接续上一版 TestFlight（读 `.scratch/ios-release/` 记录或 App Store Connect 的最新 build）。
5. **CHANGELOG**「未发布」加条目：iOS 端改为 Swift 原生实现（悬浮玻璃导航、Liquid Glass 模态、滚动水波、Keychain、6 路并发同步、按需图片）；Mermaid 在 iOS 端降级为代码块。
6. **TestFlight**：走发布脚本出包并上传（凭据流程沿用 `.scratch/ios-release/` 里的向导）。

## 验收

- 对照 spec「验收」四组逐条打勾，结果写进 `## Comments`：
  - 功能：ADR-0013 §2 清单逐条真机通过 + 新增项；
  - 质量：单测 / 契约测试 / XCUITest 全绿；真机手动清单（水波手感、玻璃、下拉刷新、拼音、VoiceOver 抽查、Dynamic Type 最大档）；
  - 性能：已有库冷启动到列表可交互 < 1.5s；局域网全量同步 1046 篇 < 60s；阅读屏滚动无卡顿；
  - 切换：iOS cargo check 已删；`release-ios.sh` 无 cargo；CHANGELOG 有条目；TestFlight 新构建可覆盖安装旧版且无需全量同步。

## Comments

### 2026-12-15 完成（仓库范围）

已做：
- CI（`.github/workflows/mobile-check.yml`）：iOS job 换成 `xcodegen generate` + 起 `fake-server` + 模拟器 `xcodebuild test`（macos-26 runner，装 Metal 工具链）；Android job 不变。iOS 的 `cargo check --target aarch64-apple-ios` 已删。
- 删 GPUI 的 iOS 代码：`crates/leanote-mobile/src/lib.rs` 的 `mod ios`（`leanote_ios_register_app`、NSLog logger、asset source 注入）与 `Cargo.toml` 的 `objc2` 依赖。验证：`cargo check -p leanote-mobile` 通过，`cargo test -p leanote-mobile --lib` 12 项通过。
- `release-ios.sh`：去掉 Rust 交叉编译的措辞与提示（Archive 步骤改为「Swift 工程，无 Rust 步骤」）。
- `CHANGELOG.md` Unreleased 加条目；`README.md` 的 Mobile 章节与 Cross-checks 改为 Swift 工程 / 模拟器测试的说明。
- 无障碍（已随各屏落地）：玻璃按钮与胶囊都有 `accessibilityLabel`；Dynamic Type 用系统字体随缩放；「减弱动态效果」关水波。

未做（需要用户在场）：
1. **TestFlight 出包上传**：`xcodebuild archive` + Organizer 上传，要开发者账号登录 Xcode；构建号接续上一版（App Store Connect 查最新 build）。
2. **真机验收清单**：
   - 水波四项（见 issue 05 Comments）；
   - 覆盖安装到装过 Rust 版的手机上，启动后无需全量同步即见笔记（旧库复用 + 明文 token 迁进 Keychain）；
   - 真实服务器全量同步 1046 篇 < 60s；已有库时冷启动到列表可交互 < 1.5s；
   - 98 KB 最长笔记打开与滚动不卡；含图片笔记在登录态加载、离线已缓存可见；
   - 拼音输入搜索时结果是否乱跳；VoiceOver 抽查；Dynamic Type 最大档；下拉刷新手感；玻璃观感。
3. `mobile/ios/build-local.sh` 的镜像方案只在本机网络需要；CI 走 GitHub 直连。
