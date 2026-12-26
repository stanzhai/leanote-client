//! leanote 移动端壳（issue 02）：登录门 + 底部 Tab 骨架。
//! 平台层 = vendored gpui-pre-mobile；数据 = leanote-core 直连。

pub mod app;
pub mod fake;
pub mod i18n;
pub mod login;
pub mod notes_tab;
pub mod prefs;
pub mod search_tab;
pub mod settings_tab;
pub mod theme;

/// Issue 01 spike 的双 target check 钩子，保留作冒烟。
pub fn platform_ok() -> &'static str {
    let _ = gpui_mobile::target_platform();
    "gpui-mobile"
}

use gpui_kit::Focusable;

/// 收起系统键盘 = 焦点离开当前文本输入：iOS 端随 FocusLost 自动
/// hide_keyboard（vendor/gpui-pre-mobile/src/ios/window.rs）。InputEvent
/// 订阅回调拿不到 Window，用构造期捕获的窗口句柄转一手——不能用
/// `cx.active_window()`：iOS 平台是返回 None 的 stub（issue 16）。
pub(crate) fn blur_active_input(w: gpui_kit::AnyWindowHandle, cx: &mut gpui_kit::App) {
    let _ = w.update(cx, |_, window, cx| window.blur(cx));
}

/// 表单回车链：焦点移到下一个输入框（登录 host→email→password）。
pub(crate) fn focus_input(
    w: gpui_kit::AnyWindowHandle,
    next: &gpui_kit::Entity<gpui_kit::component::input::InputState>,
    cx: &mut gpui_kit::App,
) {
    let handle = next.read(cx).focus_handle(cx);
    let _ = w.update(cx, |_, window, cx| window.focus(&handle, cx));
}

// ── Android 入口（issue 10）─────────────────────────────────────────────────

#[cfg(target_os = "android")]
mod android {
    use super::app::MobileApp;
    use gpui::App;
    use gpui::WindowOptions;
    use gpui_kit::component::Root;
    use gpui_kit::prelude::*;
    use gpui_mobile::android::jni;

    #[no_mangle]
    fn android_main(app: android_activity::AndroidApp) {
        android_logger::init_once(
            android_logger::Config::default()
                .with_max_level(log::LevelFilter::Info)
                .with_tag("leanote-mobile"),
        );
        jni::install_panic_hook();

        // Android 窗口在 MainEvent::InitWindow 后才存在：run 回调延迟到
        // surface 就绪（gpui-mobile 语义），Application 必须活在整个循环上。
        let _platform = jni::init_platform(&app);
        // Android has no HOME; core's app_data_dir() needs the app-internal
        // files dir injected before any core init (see leanote-core
        // DATA_DIR_ENV).
        if let Some(files) = app.internal_data_path() {
            std::env::set_var("LEANOTE_DATA_DIR", files);
        }
        let shared = match jni::shared_platform() {
            Some(s) => s,
            None => {
                log::error!("android_main: shared_platform() returned None");
                return;
            }
        };

        gpui::Application::with_platform(shared.into_rc())
            .with_assets(gpui_kit::assets::AllAssets)
            .run(|cx: &mut App| {
                gpui_kit::init(cx);
                // gpui 0.3 opens windows asynchronously; keep the old
                // fail-loud behavior instead of silently dropping the result.
                let open = cx.open_window(WindowOptions::default(), |window, cx| {
                    let content = cx.new(|cx| MobileApp::new(window, cx));
                    cx.new(|cx| Root::new(content, window, cx))
                });
                cx.spawn(async move |_| open.await.expect("open leanote mobile window"))
                    .detach();
            });
    }
}

