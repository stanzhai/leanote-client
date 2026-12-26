import XCTest

/// 冒烟：登录（对 fake-server）→ 全量同步 → 就绪 → 三态切换 → 阅读屏进入与边缘右滑返回 → 底部搜索栏。
final class SmokeUITests: XCTestCase {
    private func shot(_ app: XCUIApplication, _ name: String) {
        let attachment = XCTAttachment(screenshot: app.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    /// 导航返回动画期间分段胶囊会重新布局，过早 tap 会落到旁边的「更多」上；等布局稳定再点。
    private func popThenTapSegment(_ app: XCUIApplication, _ back: XCUIElement, _ name: String) {
        back.tap()
        let segment = app.buttons[name]
        XCTAssertTrue(segment.waitForExistence(timeout: 5))
        Thread.sleep(forTimeInterval: 1)
        segment.tap()
    }

    func testShellSmoke() throws {
        let server = ProcessInfo.processInfo.environment["FAKE_SERVER_URL"] ?? "http://127.0.0.1:18099"
        let app = XCUIApplication()
        app.launchArguments += ["-reset-state"]
        app.launch()

        let host = app.textFields["login.host"]
        XCTAssertTrue(host.waitForExistence(timeout: 10))
        host.tap(); host.typeText(server)
        let email = app.textFields["login.email"]
        email.tap(); email.typeText("user@example.com")
        let password = app.secureTextFields["login.password"]
        password.tap(); password.typeText("right-password")
        shot(app, "00-login")
        app.buttons["login.submit"].tap()

        // iOS 的「保存密码？」系统弹窗会盖住同步屏；它出现的时机不定，轮询点掉
        let notNow = app.buttons["以后"]
        let start = app.buttons["开始使用"]
        let deadline = Date().addingTimeInterval(40)
        while Date() < deadline {
            if notNow.exists { notNow.tap() }
            if start.exists && start.isHittable { break }
            Thread.sleep(forTimeInterval: 0.5)
        }
        XCTAssertTrue(start.waitForExistence(timeout: 5), "全量同步应到达完成摘要")
        shot(app, "01-sync-done")
        start.tap()

        XCTAssertTrue(app.buttons["笔记本"].waitForExistence(timeout: 10))
        shot(app, "02-home-recent")

        app.buttons["笔记本"].tap()
        XCTAssertTrue(app.staticTexts["AI札"].waitForExistence(timeout: 5))
        shot(app, "03-home-notebooks")
        // 下钻：Work → 子笔记本「iOS」+ 直接笔记
        app.staticTexts["Work"].tap()
        let contains = { (needle: String) in NSPredicate(format: "label CONTAINS %@", needle) }
        XCTAssertTrue(app.staticTexts.matching(contains("Work / iOS")).firstMatch.waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts.matching(contains("Sync plan")).firstMatch.waitForExistence(timeout: 5))
        shot(app, "03b-notebook-drilldown")
        popThenTapSegment(app, app.navigationBars.buttons.firstMatch, "标签")
        XCTAssertTrue(app.staticTexts["ios"].waitForExistence(timeout: 5), "应切到标签页（而非误触旁边的「更多」打开设置）")
        shot(app, "04-home-tags")
        app.staticTexts["ios"].firstMatch.tap()
        XCTAssertTrue(app.staticTexts["FTS5 bigram"].waitForExistence(timeout: 5))
        popThenTapSegment(app, app.navigationBars.buttons.firstMatch, "最近")
        let row = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "FTS5 bigram")).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 5))
        row.tap()
        XCTAssertTrue(app.buttons["分享"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "中文两字一组")).firstMatch.waitForExistence(timeout: 5))
        shot(app, "05-reader")
        app.navigationBars.buttons.firstMatch.tap()

        // 渲染：代码块卡片（复制按钮）、任务列表、表格
        let shell = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "Swift shell")).firstMatch
        XCTAssertTrue(shell.waitForExistence(timeout: 5))
        shell.tap()
        XCTAssertTrue(app.buttons["分享"].waitForExistence(timeout: 5))
        Thread.sleep(forTimeInterval: 1)
        shot(app, "05b-reader-rendered")
        XCTAssertTrue(app.buttons["复制代码"].waitForExistence(timeout: 5), "代码块卡片应有复制按钮")
        // 长按正文选中文字。真机上曾在此崩溃（Textual 用过期 TextPosition 下标越界，见 patches/README）；
        // 模拟器上 Textual 的选择层不出「拷贝」菜单，所以只断言长按后 app 仍在前台。
        app.staticTexts["Swift shell"].firstMatch.press(forDuration: 1.0)
        XCTAssertEqual(app.state, .runningForeground, "长按正文不应崩溃")
        shot(app, "05e-reader-selection")
        app.tap()
        app.navigationBars.buttons.firstMatch.tap()

        let ripple = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "Scroll ripple")).firstMatch
        XCTAssertTrue(ripple.waitForExistence(timeout: 5))
        ripple.tap()
        XCTAssertTrue(app.buttons["分享"].waitForExistence(timeout: 5))
        Thread.sleep(forTimeInterval: 1)
        shot(app, "05c-reader-math-mermaid")
        app.swipeUp()
        Thread.sleep(forTimeInterval: 0.5)
        shot(app, "05d-reader-math-scrolled")

        // 系统导航栏透明时，边缘右滑返回是否仍然生效
        let start2 = app.coordinate(withNormalizedOffset: CGVector(dx: 0.01, dy: 0.5))
        let end = app.coordinate(withNormalizedOffset: CGVector(dx: 0.8, dy: 0.5))
        start2.press(forDuration: 0.1, thenDragTo: end)
        XCTAssertTrue(app.buttons["笔记本"].waitForExistence(timeout: 5))

        let search = app.searchFields.firstMatch
        XCTAssertTrue(search.waitForExistence(timeout: 5), "底部搜索栏应可见")
        search.tap()
        search.typeText("并发")
        XCTAssertTrue(app.staticTexts["Sync plan"].waitForExistence(timeout: 5), "搜索应命中正文含「并发」的笔记")
        shot(app, "06-search")
        app.buttons["关闭"].firstMatch.tap()   // iOS 26 底部搜索栏的收起按钮

        // 长按预览卡（玻璃模态）：打开 → 阅读屏
        let target = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "Swift shell")).firstMatch
        XCTAssertTrue(target.waitForExistence(timeout: 5))
        target.press(forDuration: 1.0)
        let open = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "打开")).firstMatch
        XCTAssertTrue(open.waitForExistence(timeout: 5), "长按应弹出预览卡")
        shot(app, "07-preview-card")
        open.tap()
        XCTAssertTrue(app.buttons["分享"].waitForExistence(timeout: 5))
        app.navigationBars.buttons.firstMatch.tap()

        // 设置（玻璃模态 sheet）：切英文验证语言切换
        app.buttons["更多"].tap()
        app.buttons["设置"].tap()
        XCTAssertTrue(app.staticTexts["外观"].waitForExistence(timeout: 5))
        shot(app, "08-settings")
        let english = app.buttons["English"]
        XCTAssertTrue(english.waitForExistence(timeout: 5))
        english.tap()
        XCTAssertTrue(app.buttons["Notebooks"].waitForExistence(timeout: 5), "切英文后分段胶囊应显示 Notebooks")
        shot(app, "09-settings-english")
        app.buttons["Simplified Chinese"].tap()
        app.buttons["完成"].tap()
    }
}
