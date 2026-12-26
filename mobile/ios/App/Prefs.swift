import SwiftUI

/// 本地偏好（UserDefaults）：外观、语言、滚动水波开关。登出时保留（spec「登出」）。
@MainActor
@Observable
final class Prefs {
    enum Appearance: String, CaseIterable, Identifiable {
        case system, light, dark
        var id: String { rawValue }

        var colorScheme: ColorScheme? {
            switch self {
            case .system: nil
            case .light: .light
            case .dark: .dark
            }
        }

        var title: LocalizedStringKey {
            switch self {
            case .system: "跟随系统"
            case .light: "浅色"
            case .dark: "深色"
            }
        }
    }

    enum Language: String, CaseIterable, Identifiable {
        case system, zhHans = "zh-Hans", en
        var id: String { rawValue }

        var title: LocalizedStringKey {
            switch self {
            case .system: "跟随系统"
            case .zhHans: "简体中文"
            case .en: "English"
            }
        }
    }

    static let shared = Prefs()

    private let defaults: UserDefaults

    var appearance: Appearance {
        didSet { defaults.set(appearance.rawValue, forKey: "appearance") }
    }
    var language: Language {
        didSet { defaults.set(language.rawValue, forKey: "language") }
    }
    var scrollRipple: Bool {
        didSet { defaults.set(scrollRipple, forKey: "scrollRipple") }
    }

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        appearance = Appearance(rawValue: defaults.string(forKey: "appearance") ?? "") ?? .system
        language = Language(rawValue: defaults.string(forKey: "language") ?? "") ?? .system
        scrollRipple = defaults.object(forKey: "scrollRipple") as? Bool ?? true
    }

    /// 手动选了语言时给 SwiftUI `Text` 用的 locale；跟随系统返回 nil。
    var locale: Locale? {
        language == .system ? nil : Locale(identifier: language.rawValue)
    }

    /// 手动选了语言时的字符串包；跟随系统返回 nil（用默认包）。
    var bundle: Bundle? {
        guard language != .system, let path = Bundle.main.path(forResource: language.rawValue, ofType: "lproj") else { return nil }
        return Bundle(path: path)
    }
}

@MainActor
extension String {
    /// 按用户选的语言查字符串包（SwiftUI 的 `Text` 走 `\.bundle` 环境，`String(localized:)` 不走）。
    var localized: String {
        String(localized: String.LocalizationValue(self), bundle: Prefs.shared.bundle ?? .main)
    }
}
