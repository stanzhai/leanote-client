# Issue 04: 阅读屏——Textual 排版、公式、任务列表、图片、链接、分享、预览卡内容

Status: done (2026-12-15；真机上的图片加载与 98 KB 长笔记顺延到 issue 06 的真机清单)

spec：`.scratch/ios-swift/spec.md`「阅读屏」。依赖 Issue 03（滚动水波在第 05 单，此处不做）。

## 需求

1. **排版**：Textual 0.5.0 `StructuredText(markdown:, syntaxExtensions: [.math])` 放在 `ScrollView { VStack }`（`LazyVStack` 中不渲染）。以 `.gitHub` 预设为底调主题：表格 = 圆角描边卡片；代码块 = 圆角卡片 + 左上语言标签 + 右上复制按钮；正文系统字体随 Dynamic Type，代码 SF Mono；浅深色都成立。
2. **预处理**（渲染前对 Markdown 源做，幂等）：
   - 任务列表 `- [ ]` / `- [x]` → `☐ ` / `☑ `；
   - 独立 `$$…$$` 段落 → 可渲染写法：先验证 ```` ```math ```` 代码块能否排版，不行再降级为代码块 + 一行提示；
   - ```` ```mermaid ```` 代码块保留并加一行「iOS 端不渲染 Mermaid」提示；
   - 富文本（`IsMarkdown=false`）先经 Demark（JavaScriptCore 引擎）转 Markdown 再走同一管线。
3. **图片**：实现 Textual 的 `AttachmentLoader`：把 `leanote://file/getImage?fileId=…` 解析为带 token 的服务器 URL，URLSession 拉取 + 磁盘缓存（约 60 行，缓存目录 `Library/Caches/leanote-images`）；失败显示占位。
4. **全屏图片查看器**：点击图片进入，双指缩放、保存到相册、分享；系统 sheet 呈现。
5. **链接**：SFSafariViewController 应用内打开。
6. **顶部 chrome**：常驻的返回圆钮、标题胶囊（笔记本 · 相对时间）、动作胶囊（分享：Markdown 文本走系统分享面板）；内容从其下滚过，系统滚动边缘渐隐。
7. **文本选择**：`.textual.textSelection(.enabled)`。
8. **长按预览卡的内容层**（呈现方式在第 05 单）：标题、笔记本徽章、日期、正文前约 800 字的渲染结果（复用同一主题），按钮「打开」「分享」。

## 测试

- Swift Testing：三组预处理函数（任务列表、`$$` 段落、mermaid）与 Demark 转换（fixture 取本地库里 15 篇富文本的脱敏样本）；图片 URL 解析与缓存键。

## 验收

- 模拟器打开含表格、代码块、任务列表、行内与块级公式、图片的笔记，截图留 `## Comments`；块级公式要么排版成功，要么已记录降级原因。
- 98 KB 的最长笔记打开与滚动不卡；Dynamic Type 最大档排版不溢出。
- 真机：图片在登录态下可加载，离线时已缓存图片可见、未缓存显示占位。

## Comments

### 2026-12-15 完成

- `mobile/ios/build-local.sh test` 全绿：23 项 Swift Testing（新增任务列表 / `$$` 块 / Mermaid 提示 / 幂等的预处理、Demark 富文本转换、图片 URL 映射）+ XCUITest 冒烟新增「Swift shell」（复制代码按钮可见）与「Scroll ripple」（公式与 Mermaid）两篇。截图在 `.scratch/ios-swift/screenshots/05b-reader-rendered.png`、`05c-reader-math-mermaid.png`。
- 第 8 条（长按预览卡的内容层）就是 `Reader/NoteBodyView.swift`，呈现方式在 issue 05 接。

实现中定下的事：

- **Textual 的自定义块样式必须写在 `.textual.structuredTextStyle(.gitHub)` 外层**：离视图更近的 environment 修饰符优先，整体样式会把内层的 `codeBlockStyle` / `tableStyle` 盖掉（README 的示例顺序是反的，实测 `makeBody` 根本不被调用）。
- **swiftui-math 0.1.0 把独占一段的公式排错**：`$$E = mc^2$$`、`$$a_i$$` 的上下标掉到行首、整式右移；同一公式混在文字里正常。试过无效的：追加 `\,`、`\;`、`\quad`、`{}`、`\text{ }`、`\phantom`（不支持）、零宽字符、`\displaystyle`、等 400ms 再渲染一遍。**有效**：把公式包进 `\begin{aligned}& … \end{aligned}`（必须带 `&`，不带会显示成文档图标占位）。`MarkdownPreprocess` 对所有 `$$` 块和「整段只有一个 `$…$`」的段落统一包一层。
- `$$…$$` 块在 Textual 里不预处理就是原文，所以统一改成 ```` ```math ```` 代码块再走上面的包装；公式块与代码块共用 `LeanoteCodeBlockStyle`。
- 正文里与标题相同的开头 `# 一级标题` 会被去掉（大标题已经单独显示）。
- Textual 的 `ImageAttachment` 是 internal，自定义加载器要自己实现 `Attachment` 协议（`NoteImageAttachment`：`UIImage` + 点击回调）。
- 图片：`leanote://file/getImage?fileId=` 映射成带 token 的服务器 URL，磁盘缓存在 `Library/Caches/leanote-images`；fake-server 没有图片，加载链路只做了 URL 映射的单测，真机核对留到 issue 06。
