# 上游依赖的本地补丁

`build-local.sh mirrors` 从上游 tarball 建本地镜像。目录里有 `<包名>*.patch` 时，上游 tag 保持原样，
按文件名顺序逐个应用，每应用一个就打一个 patch 号 +1 的 tag（如上游 `0.5.0` + 两个补丁 → `0.5.1`、`0.5.2`），
`project.yml` 固定到最后一个。补丁文件名的前缀顺序必须和 patch 号一致。
不复用上游 tag：SPM 不允许同一个 version 换 revision（报 "does not match previously recorded value"）。

镜像重建后 SPM 不会自动拿新 tag：bare clone 已存在就不 fetch，被删的会从全局缓存恢复，版本→revision
还有一份独立记录。换版本号（新补丁 → 新 patch 号）最省事，改 `project.yml` 后清这几处再构建：

```sh
cd mobile/ios
rm -rf build/SourcePackages/checkouts/textual build/SourcePackages/repositories/textual-* \
  ~/Library/Caches/org.swift.swiftpm/repositories/textual-* \
  ~/Library/Developer/Xcode/DerivedData/Leanote-*/SourcePackages \
  Leanote.xcodeproj/project.xcworkspace/xcshareddata/swiftpm/Package.resolved
```

## textual-balanced-concat.patch（Textual 0.5.0 → 0.5.1）

`Text.init(attributedString:)` 把每个 run 做成一个 `Text`，再用 `reduce` 以 `+` 顺序拼接。
`Text + Text` 是左嵌套，`Text.resolve` 的递归深度等于 run 数。

代码块经语法高亮后每个 token 一个 run，几百行的源码上千个 token，真机（主线程栈 512KB）
上 `EXC_BAD_ACCESS` 栈溢出；模拟器栈是 1MB，复现不了。

改为相邻两两合并成平衡树，深度 log₂N。上游修复后删除此补丁，`project.yml` 改回 `from: 0.5.x`。

## textual-clamp-stale-position.patch（Textual 0.5.1 → 0.5.2）

长按选中正文后，系统弹「拷贝」菜单时会调 `offset(from:to:)`，用持有的 `TextPosition` 去查
`TextLayoutCollection`。长按本身触发了重新布局，`layouts` 已变，而 `setLayoutCollection` 只协调
`selectedRange` 两端，UIKit 攥着的其他 `TextPosition` 没被协调，旧 indexPath 在
`localCharacterRange(at:)` 里直接下标 → `Array._checkSubscript` trap（`EXC_BREAKPOINT`）。

改为逐级夹到最后一个元素，空集合回 `0..<0`。它是所有 indexPath 下标的公共入口
（`characterIndex(at:)` / `localCharacterIndex(at:)` 都经过它）。上游修复后删除。
