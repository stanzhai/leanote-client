import XCTest

/// 覆盖安装验收：不带 `-reset-state` 启动。装过 Rust 版的手机上应直接进入列表（旧库复用 + Keychain 迁移）；
/// 否则回登录页，此时若给了 `DEVICE_FAKE_SERVER_URL`（手机可达的 fake-server 局域网地址）就走登录兜底。
/// 随后进第一篇笔记并滑动，截图留给水波效果的人工核对。
final class DeviceAcceptanceTests: XCTestCase {
    private func shot(_ app: XCUIApplication, _ name: String) {
        let attachment = XCTAttachment(screenshot: app.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    func testOverwriteInstallThenRead() throws {
        let app = XCUIApplication()
        app.launch()

        var migrated = true
        let host = app.textFields["login.host"]
        if host.waitForExistence(timeout: 6) {
            migrated = false
            guard let server = ProcessInfo.processInfo.environment["DEVICE_FAKE_SERVER_URL"] else {
                shot(app, "d00-login-no-server")
                throw XCTSkip("装过 Rust 版才验证覆盖安装；未给 DEVICE_FAKE_SERVER_URL，跳过登录兜底")
            }
            host.tap(); host.typeText(server)
            let email = app.textFields["login.email"]
            email.tap(); email.typeText("user@example.com")
            let password = app.secureTextFields["login.password"]
            password.tap(); password.typeText("right-password")
            app.buttons["login.submit"].tap()
            let start = app.buttons["开始使用"]
            let deadline = Date().addingTimeInterval(60)
            while Date() < deadline {
                if app.buttons["以后"].exists { app.buttons["以后"].tap() }
                if start.exists && start.isHittable { break }
                Thread.sleep(forTimeInterval: 0.5)
            }
            XCTAssertTrue(start.waitForExistence(timeout: 5), "全量同步应到达完成摘要")
            start.tap()
        }
        XCTAssertTrue(app.buttons["笔记本"].waitForExistence(timeout: 15), "启动应进入列表")
        shot(app, migrated ? "d01-launch-migrated" : "d01-launch-after-login")

        // 第一行笔记：行是高按钮，工具条上的按钮都矮
        var opened = false
        for button in app.buttons.allElementsBoundByIndex.prefix(20) where button.frame.height > 50 {
            button.tap()
            if app.buttons["分享"].waitForExistence(timeout: 5) { opened = true; break }
        }
        XCTAssertTrue(opened, "最近列表里应能点开一篇笔记")
        Thread.sleep(forTimeInterval: 1.5)
        shot(app, "d02-reader-top")

        // 快滑：松手后滚动视图还在减速，水波包络应仍在起波
        let top = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.25))
        let bottom = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.8))
        bottom.press(forDuration: 0.05, thenDragTo: top, withVelocity: .fast, thenHoldForDuration: 0)
        shot(app, "d03-ripple-fast-a")
        shot(app, "d03-ripple-fast-b")
        top.press(forDuration: 0.05, thenDragTo: bottom, withVelocity: .fast, thenHoldForDuration: 0)
        shot(app, "d04-ripple-fast-back")
        Thread.sleep(forTimeInterval: 2)
        shot(app, "d05-settled")
        bottom.press(forDuration: 0.05, thenDragTo: top, withVelocity: .slow, thenHoldForDuration: 0.3)
        shot(app, "d06-ripple-slow-hold")
    }
}
