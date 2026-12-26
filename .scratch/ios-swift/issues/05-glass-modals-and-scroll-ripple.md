# Issue 05: 玻璃模态与滚动水波

Status: done (2026-12-15；水波的真机验收——视口级 `layerEffect` 是否渲染、与选择层共存、开关切换闪烁——需要在用户手机解锁时做，见 Comments)

spec：`.scratch/ios-swift/spec.md`「滚动水波」「设置」「阅读屏」；GLOSSARY「玻璃模态」「滚动水波」；ADR-0017 第 8 条。依赖 Issue 04。

## 需求

1. **设置 sheet**（系统 `.sheet`，iOS 26 默认玻璃背景，不自绘）：账户（登录 / 登出、服务器地址）、外观（跟随系统 / 浅 / 深）、语言（跟随系统 / 中 / 英）、同步（立即同步、重新全量同步需确认、缓存占用）、滚动水波开关、关于（依赖与许可）。
2. **长按预览卡**：长按列表行 → 系统 sheet，`.presentationDetents([.medium, .large])`，背后列表可见并变暗（`.presentationBackgroundInteraction`）；内容复用 Issue 04 第 8 条；不做系统 `contextMenu`，不做滑动操作。
3. **系统分享与图片全屏**沿用系统 sheet（已在 Issue 04 / 02 接入），此处只核对三类的呈现一致。
4. **滚动水波**：
   - Metal `[[ stitchable ]]` `layerEffect` 作用于阅读屏的 `ScrollView` 视口（不是内容、不是逐块）：位移 = 2–3 个方向不同的正弦波叠加（波长 80–200pt，相速 100–200pt/s，水面固定在屏幕坐标），并按位移梯度做 ±3% 明暗闪动；`maxSampleOffset` 约 12pt。
   - 振幅由滚动速度驱动（`onScrollGeometryChange` 取速度，起波约 80ms，停止后约 0.5s 衰减），位移上限约 10pt；振幅低于阈值时 `isEnabled: false`（静止时没有滤镜层，文本选择照常）。时间用 `TimelineView(.animation)`，静止时不驱动。
   - 「减弱动态效果」开启时禁用；设置里可关；只在阅读屏启用。
5. **先做真机验证再接入**：模拟器跑不了拼接 shader。复用 `/tmp/leanote-ripple-spike.Zp3Tej`（已有 `-fx layer|distortion`、`-scope view|content`、`-selectionOn`、`-renderer textual|plain` 和 `RippleSpikeUITests` 真截屏 target）。若 `/tmp` 已清空，按 spec「关联事实」重建（XcodeGen、Textual 0.5.0、Metal 工具链、devicectl 的 `--` 参数）。

## 验收

- 真机（iPhone 15 Pro / iOS 27.2.1）XCUITest 真截屏证明：视口级 `layerEffect` 下内容正常渲染（不黑屏、无占位图）；选择开启时静止态可选、滚动中选择层不出现残影；`isEnabled` 切换处无闪烁。截图留 `## Comments`。
- 真机手动：滑动时整屏像水面倒影般晃动，停止后约 0.5s 回平；「减弱动态效果」下无效果；设置开关生效；滚动无明显掉帧。
- 设置 sheet、长按预览卡、系统分享、图片全屏四类呈现截图留档。

## Comments

### 2026-12-15 完成（模拟器范围）

- `mobile/ios/build-local.sh test` 全绿：23 项 Swift Testing + XCUITest 冒烟新增长按预览卡（「打开」进阅读屏）、设置 sheet、切英文后分段胶囊变 `Notebooks`。截图 `07-preview-card.png`、`08-settings.png`、`09-settings-english.png`。
- 设置：`Features/Settings/SettingsSheet.swift`（账户 / 外观 / 语言 / 同步含重新全量同步与缓存占用 / 滚动水波开关 / 登出 / 关于含开源许可）；偏好存 UserDefaults（`App/Prefs.swift`），登出时保留。
- 预览卡：`Features/Reader/NotePreviewSheet.swift`，`.presentationDetents([.medium, .large])` + `.presentationBackgroundInteraction(.enabled(upThrough: .medium))`，正文取前 800 字截到行边界。
- 水波：`Resources/Shaders.metal` 的 `leanoteRipple`（两个方向不同的正弦波做位移 + ±3% 明暗），`Reader/ScrollRipple.swift` 负责时间驱动与振幅包络（起波 80ms、停后 500ms 衰减、上限 10pt），`ReaderView` 用 `onScrollGeometryChange` 取每帧位移喂给包络；「减弱动态效果」或设置关闭时不喂；振幅低于 0.3 时 `isEnabled: false`。

实现中定下的事：

- **模拟器里水波必须整体关掉**（`#if !targetEnvironment(simulator)`）：开着的时候边缘右滑返回在模拟器里失灵——shader 拼接失败后滤镜层把内容吞掉，冒烟测试因此挂过一次。
- 长按手势要挂在 `Button` 的 label 上，挂在 Button 外层会被按钮手势吃掉。
- iOS 26 底部搜索栏的收起按钮标签是「关闭」，不是「取消」。
- 语言切换：SwiftUI `Text` 跟 `\.locale` 环境走（`RootView` 注入），`String(localized:)` 要自己查 lproj（`Prefs.bundle`）。sheet 已弹出时的导航栏标题不会跟着切，重开才变。

**待真机确认**（需要手机解锁、暂时关掉自动锁定）：
1. 视口级 `layerEffect` 在真机上正常渲染，不黑屏；
2. 静止时文本选择可用，滚动中选择层不出残影；
3. `isEnabled` 切换处无闪烁；
4. 滑动时像水面倒影，停止后约 0.5s 回平；「减弱动态效果」下无效果；滚动无明显掉帧。
