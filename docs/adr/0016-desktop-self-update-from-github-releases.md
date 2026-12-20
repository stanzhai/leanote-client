# ADR-0016: 桌面端自更新 — 基于 GitHub Releases 的应用内更新

- 状态：Accepted（2026-12-15）
- 关联：`.github/workflows/release.yml`；`scripts/package-macos.sh` / `package-linux.sh` / `package-windows.ps1`；`crates/leanote-app/src/updater.rs`、`updater_win_sign.rs`、`build.rs`；ADR-0008 跨平台发布、ADR-0012 发布签名与公证

## 背景

- 版本只存在于 git tag：`Cargo.toml` 的 `3.1.0` 从不随发布递增，应用自己不知道运行的是哪个版本，也没有更新通道——用户要自己去 GitHub 下载 DMG / zip / AppImage 覆盖安装。
- 三个平台的产物形态不同：macOS 只有 DMG，Windows 是 NSIS 安装器 + 便携 zip，Linux 是 AppImage + deb。
- GitHub 的下载域名在大陆经常不可达（`fonts.rs` 下载霞鹜文楷时已经在走加速镜像）。
- 自动更新是一条新的代码执行通道：被攻破的 release 或镜像可以把任意二进制推给所有用户，下载的内容必须校验。

## 决策

1. **发现**：GitHub REST `releases/latest`（未鉴权，60 次/小时/IP）。启动 10 秒后、每 6 小时、首次同步完成时各检查一次；偏好 `auto_update`（默认开，设置 → 关于）只管后台检查，手动检查不受它影响。版本按 `major.minor.patch` 比较，解析不出的一律不更新。
2. **版本来源**：`build.rs` 把 CI 传入的 `VERSION`（tag）烘进二进制（`LEANOTE_VERSION`），只有 `vX.Y.Z` 形式 tag 的构建是发布版（`IS_RELEASE`）；其余构建（`git describe`、Cargo.toml 回退）能发现新版本，但绝不替换自己。设置 → 关于 显示版本，开发构建带标记。
3. **下载**：按 `scripts/package-*` 的命名规则选取本平台产物。GitHub API 的 `digest: sha256:…` 与字节数都必须对上才落盘；直连失败后走 `fonts.rs` 的同一组大陆镜像——镜像的字节只有在有 digest 可校验时才被接受，且只对 `https://github.com/` 的 URL 启用。
4. **安装**：后台下载、校验、解包并暂存到 `<数据目录>/updates/<tag>/`；只有用户点「重启以更新」才切换安装位置，重启前先 flush 编辑器。
   - **macOS**：`hdiutil` 挂载 DMG，`ditto` 取出 `Leanote.app`，`codesign --verify --deep --strict`；运行中的应用若有 Team ID，新包必须同一 Team。切换是同卷 rename（旧包改名为 `.Leanote.app.old`，新包就位），任一步失败回滚；`/bin/sh` 助手等旧进程退出后删旧包并 `open` 新包。
   - **Windows**：取便携 zip 解包，不用 NSIS 安装器。运行中的 exe 若有 Authenticode 签名，新 exe 必须是同一签名者指纹（WinVerifyTrust + WTHelper 签名链）。运行中的 exe 只能改名不能覆盖：先改名为 `Leanote.old.exe`，写入新 exe 失败则改回；助手重启——系统自带 Windows PowerShell 的 `powershell.exe -NoProfile -Command <脚本>`，按 PID 轮询等旧进程退出（上限 30 秒，超时强杀——用户已点过重启、编辑器已 flush），再删 `Leanote.old.exe` 并 `Start-Process` 新 exe；PID、路径、日志路径经环境变量传入（与 gpui 自带 `cx.restart()` 同形），结果写 `logs/app.log`。
  - 2026-12-20 追记：Windows 助手原为 `cmd /C ping -n 3 … & start`——固定睡两秒，不等旧进程真正退出；单实例锁（`single_instance.rs`，端口 59590）到进程退出才释放，旧进程退出慢于两秒时新实例撞锁、向正在退出的旧实例转发 focus 后自己静默退出，表现为「更新后重启没起来」。撞锁现在也记一行 `app.log`（`[instance]`）。
   - **Linux**：只有 AppImage 自更新（同目录临时文件 + rename 原子替换）；deb 等包管理器安装显示「前往下载」。AppImage 没有签名体系，通道只有 TLS + digest。
5. **界面**：设置新增「关于」节——版本、自动更新开关、检查更新、立即更新 / 前往下载、发布说明、下载进度、重启以更新。有新版本待处理时，导航栏的设置按钮带角标；后台发现或下载完成各弹一次通知，点击打开设置。

## 考虑过的方案

- **Sparkle / Tauri updater / cargo-packager updater / `self_update` crate**：Sparkle 是 Objective-C 框架，接入纯 Rust 的 GPUI 应用成本高；`self_update` 只替换单文件可执行程序，会破坏 `.app` 包的签名；cargo-packager 绑定它自己的打包体系。它们都要求新增签名密钥和 CI 产物（`.tar.gz`、minisign 签名）。现有产物加上 ADR-0012 已有的 OS 级签名足够校验，不再引入第二套签名体系。
- **macOS 额外发布 `.app.tar.gz`**：`hdiutil` 方案不需要改 CI、不增加上传体积（macOS runner 已多次因磁盘不足失败）。
- **Windows 静默运行 NSIS 安装器**：安装器不记录自定义安装目录，静默安装会落到默认目录、留下两份；便携 zip 的布局与安装目录一致，直接替换更精确。
- **后台静默安装并自动重启**：会打断正在编辑的用户，重启必须由用户触发。

## 后果

- 更新只能指向含本平台产物的 release；缺产物时界面显示「前往下载」。
- 运行在无法写入的位置（App Translocation、系统级 AppImage、不可写的 `/Applications`）时安装失败并提示手动下载，不会留下半装状态。
- GitHub API 限流或离线：后台检查静默，下次再试；手动检查显示原因。`LEANOTE_NO_UPDATE_CHECK` 关闭后台检查。
- release.yml 传给构建的 `VERSION` 必须是 `vX.Y.Z` 形式的 tag，否则发布版会被当作开发构建、不能自更新。
