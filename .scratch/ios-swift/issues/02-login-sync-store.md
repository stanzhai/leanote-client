# Issue 02: 登录、同步、存储、Keychain、契约测试

Status: done (2026-12-15；两项真机验收顺延到 issue 06 的 TestFlight 构建)

spec：`.scratch/ios-swift/spec.md`「登录与登出」「同步」「存储与图片」；ADR-0017 第 1、5、6 条。依赖 Issue 01。

## 需求

1. **登录页**：服务器地址、邮箱、密码；非空校验；host 规范化（补 `https://`、去尾部斜杠）；回车按服务器 → 邮箱 → 密码 → 提交跳转；错误映射（`WrongPassword` → 「邮箱或密码错误」、连接失败 → 「无法连接服务器」、其他显示服务器原始消息）。
2. **端点**（URLSession，async/await，token 走 URL query）：`auth/login`、`user/getSyncState`、`notebook/getSyncNotebooks`、`note/getSyncNotes`、`tag/getSyncTags`（`afterUsn` 分页）、`note/getNoteContent`、`file/getImage`。请求/响应类型按 `crates/leanote-http` 的 serde 结构逐字段对照。
3. **同步状态机**（语义移植 `crates/leanote-core/src/sync.rs` 的拉取路径）：全量（概览分页 → 内容拉取，6 路并发 `TaskGroup`）与增量（`afterUsn`）；进度回调（已拉篇数 / 总数）；`NOTLOGIN` 单独成错。触发：启动静默增量、下拉刷新、设置「立即同步」；纯前台。
4. **同步 UI**：全量同步屏（进度 → 完成摘要 →「开始使用」，失败可重试，文案走 String Catalog）；增量结果玻璃提示（「+N 篇」，无变化不提示，失败也提示）；离线小胶囊「离线 · 显示本地内容」约 3 秒；NOTLOGIN → 退回登录页并提示。
5. **存储**（GRDB）：表名与列名照搬 `leanote-core`（`notebooks` / `notes` / `tags` / `accounts` + FTS5 `notes_fts`，bigram 预处理移植 `search.rs:32-104`）；读取 `user_version` 识别旧库：原地升级直接复用 Rust 版留下的库，token 迁入 Keychain 后走增量；版本无法识别则放弃旧库走全量。
6. **Keychain**：token 存 `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`；密码不落盘；登出删除。
7. **登出**：弹确认；删库与缓存，仅保留外观 / 语言偏好。

## 测试

- Swift Testing 单测：bigram 与 FTS MATCH 表达式（fixture 取自 `crates/leanote-core` 的搜索测试）、同步状态机（成功 / 部分内容失败 / NOTLOGIN / 网络中断）、旧库识别与 token 迁移、host 规范化。
- 契约测试：起 `fake-server`（Issue 01 的 bin）跑全量 + 增量 + token 失效三条路径，断言落库行数与字段。

## 验收

- 模拟器对 `fake-server` 完成全量同步，摘要数字与 seed 一致；单测与契约测试绿。
- 真机对真实服务器全量同步 1046 篇，局域网下 < 60s。
- 升级路径：在装过 Rust 版的模拟器 / 真机上覆盖安装，启动后无需全量同步即见笔记。

## Comments

### 2026-12-15 完成

- `mobile/ios/build-local.sh test` 全绿：13 项 Swift Testing（bigram / FTS 表达式 / 摘录 / 时间解析 / host 规范化 / 正文图片前缀归一化 / 表结构 v3 / upsert 与搜索 / 旧库复用与明文 token 迁移 / 登出清库 / 对 fake-server 的全量 + 增量 + 错误密码 + 坏 token）+ XCUITest 冒烟（登录 → 全量同步摘要 5/3/4/5 → 开始使用 → 三态 → 阅读屏 → 边缘右滑 → 底部搜索栏）。截图在 `.scratch/ios-swift/screenshots/00–06*.png`。
- 契约测试的对端是 `fake-server` 独立进程：模拟器与 Mac 共享 127.0.0.1，脚本先 `cargo run -p leanote-fakeserver --bin fake-server -- --port 18099`，地址经 scheme 环境变量 `FAKE_SERVER_URL` 传入。
- 真机两项（真实服务器 1046 篇 < 60s；覆盖安装复用旧库）要动用户手机上在用的 Leanote，留到 TestFlight 构建时一并验收。

实现中定下的事：

- **模拟器构建必须 ad-hoc 签名**（`CODE_SIGN_IDENTITY[sdk=iphonesimulator*]: "-"`）：免签构建里 `SecItemAdd` 报 -34018，Keychain 写不进去。测试 target 因此要 `GENERATE_INFOPLIST_FILE: YES`。
- **登录用了 `.textContentType(.password)`，iOS 会弹「保存密码？」盖住同步屏**；UI 测试里先点「以后」。
- `apply_sync_tags` 在 Rust 侧把 `usn` 传给了 `LocalIsDelete`、`now` 传给了 `Usn`（sync.rs:1790 参数错位）；Swift 按列的本义绑定。移动端标签列表按 `notes.Tags` 统计，不走 `tags` 表，行为无差异。移植规格（`.scratch/ios-swift/core-port-spec.md`）里 `apply_sync_notes` 的 VALUES 少列了一个 `0`，以 Rust 源码的 21 列为准。
- `core-port-spec.md` 是只读 agent 从 Rust 源码提取的移植规格，存在 `.scratch/ios-swift/`，后续 issue 直接引用。
