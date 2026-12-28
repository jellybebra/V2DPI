import AppKit

enum AppTheme: String {
    case light, dark, system

    var appearance: NSAppearance? {
        switch self {
        case .light: return NSAppearance(named: .aqua)
        case .dark: return NSAppearance(named: .darkAqua)
        case .system: return nil
        }
    }
}

@MainActor
final class AppearanceSettings {
    static let shared = AppearanceSettings()
    private let defaults: UserDefaults
    var theme: AppTheme {
        didSet {
            defaults.set(theme.rawValue, forKey: "interfaceTheme")
            NSApp?.appearance = theme.appearance
        }
    }
    var hideOnStartup: Bool {
        didSet { defaults.set(hideOnStartup, forKey: "hideOnStartup") }
    }
    var showInDock: Bool {
        didSet {
            defaults.set(showInDock, forKey: "showInDock")
            applyDockVisibility()
        }
    }

    func applyDockVisibility() {
        NSApp?.setActivationPolicy(showInDock ? .regular : .accessory)
    }

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        theme = AppTheme(rawValue: defaults.string(forKey: "interfaceTheme") ?? "") ?? .system
        hideOnStartup = defaults.object(forKey: "hideOnStartup") as? Bool ?? true
        showInDock = defaults.bool(forKey: "showInDock")
    }
}
