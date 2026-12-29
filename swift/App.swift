import AppKit
import Combine

@main
@MainActor
enum ZapretLocalApp {
    static func main() {
        let app = NSApplication.shared
        let delegate = AppDelegate()
        app.delegate = delegate
        withExtendedLifetime(delegate) { app.run() }
    }
}

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate, NSMenuDelegate {
    private var model: ProxyModel?
    private let updates = AppUpdates()
    private var statusItem: NSStatusItem?
    private weak var updateMenuItem: NSMenuItem?
    private var progressObserver: AnyCancellable?

    private var desktop: ManagementDesktop?
    private let finder = FinderModel()

    @objc private func showSettings() { showManagement(.settings) }

    private func installApplicationMenu() {
        let bar = NSMenu()
        let menu = NSMenu(title: "V2DPI")
        let item = NSMenuItem()
        item.submenu = menu
        bar.addItem(item)
        menu.addItem(withTitle: "О V2DPI", action: #selector(NSApplication.orderFrontStandardAboutPanel(_:)), keyEquivalent: "")
        menu.addItem(.separator())
        menu.addItem(withTitle: "Настройки…", action: #selector(showSettings), keyEquivalent: ",").target = self
        menu.addItem(.separator())
        menu.addItem(withTitle: "Скрыть V2DPI", action: #selector(NSApplication.hide(_:)), keyEquivalent: "h")
        menu.addItem(withTitle: "Скрыть остальные", action: #selector(NSApplication.hideOtherApplications(_:)), keyEquivalent: "h")
            .keyEquivalentModifierMask = [.command, .option]
        menu.addItem(withTitle: "Показать все", action: #selector(NSApplication.unhideAllApplications(_:)), keyEquivalent: "")
        menu.addItem(.separator())
        menu.addItem(withTitle: "Выйти из V2DPI", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        NSApp.mainMenu = bar
    }

    private func showManagement(_ destination: ManagementPage? = nil) {
        guard let model else { return }
        updates.check()
        model.refreshServers()
        finder.load()
        if desktop == nil {
            desktop = ManagementDesktop(model: model, finder: finder, updates: updates)
        }
        desktop?.show(destination)
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        AppearanceSettings.shared.applyDockVisibility()
        if let id = Bundle.main.bundleIdentifier,
           let existing = NSRunningApplication.runningApplications(withBundleIdentifier: id)
            .first(where: { $0.processIdentifier != ProcessInfo.processInfo.processIdentifier }) {
            existing.activate(options: [])
            NSApp.terminate(nil)
            return
        }
        NSApp.appearance = AppearanceSettings.shared.theme.appearance
        // Start the saved proxy session on launch, even before opening the menu.
        let model = ProxyModel()
        self.model = model
        model.listenForLiveRequests()
        installApplicationMenu()
        updates.start()
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        statusItem = item
        guard let button = item.button else { return }
        let image = Bundle.main.url(forResource: "tray@2x", withExtension: "png")
            .flatMap { NSImage(contentsOf: $0) }
            ?? NSImage(systemSymbolName: "network", accessibilityDescription: "V2DPI")
        image?.size = NSSize(width: 18, height: 18)
        image?.isTemplate = true
        button.image = image
        button.toolTip = "V2DPI"
        button.setAccessibilityLabel("V2DPI")
        let menu = NSMenu(title: "V2DPI")
        menu.autoenablesItems = false
        menu.delegate = self
        item.menu = menu
        progressObserver = updates.$progress.sink { [weak self] value in
            if let value { self?.updateMenuItem?.title = value.title }
        }
        if !AppearanceSettings.shared.hideOnStartup { showManagement() }
    }

    private func importClipboard(_ model: ProxyModel) {
        let clipboard = NSPasteboard.general
        guard let source = clipboard.string(forType: .URL) ?? clipboard.string(forType: .string) else {
            model.notice = "Скопируйте ссылку на подписку"
            return
        }
        Task {
            do {
                try await model.importSubscription(source)
            } catch {
                model.notice = error.localizedDescription
            }
        }
    }

    func menuNeedsUpdate(_ menu: NSMenu) {
        guard let model else { return }
        model.refreshServers()
        menu.removeAllItems()
        @discardableResult
        func command(_ title: String, _ action: Selector?, in parent: NSMenu,
                     enabled: Bool = true, key: String = "") -> NSMenuItem {
            let isMainMenu = parent === menu
            let label = menuLabel(title, font: parent.font, width: isMainMenu ? 212 : 400,
                                  keepEnding: !isMainMenu)
            let item = parent.addItem(withTitle: label, action: action, keyEquivalent: key)
            if label != title {
                item.toolTip = title
                item.setAccessibilityLabel(title)
            }
            item.target = self
            item.isEnabled = enabled
            return item
        }
        func submenu(_ title: String, enabled: Bool) -> NSMenu {
            let item = command(title, nil, in: menu, enabled: enabled)
            let sub = NSMenu(title: item.title)
            sub.autoenablesItems = false
            item.submenu = sub
            return sub
        }
        command(["V2DPI", updates.installedVersion].compactMap { $0 }.joined(separator: " "),
                nil, in: menu, enabled: false)
        command(model.isConnected ? "Выключить прокси" : "Включить прокси",
                #selector(toggleProxy), in: menu, enabled: !model.busy)
        menu.addItem(.separator())
        let profiles = model.catalog.profiles.map { ($0.key, "Встроенный профиль") }
            + model.personalConfigurations.map { ($0.key, $0.name) }
        let profileName = profiles.first { $0.0 == model.state.selectedProfileID }?.1 ?? "Выбрать профиль"
        let profileMenu = submenu("Профиль: " + profileName, enabled: !model.busy && !profiles.isEmpty)
        for (key, name) in profiles {
            let item = command(name, #selector(chooseProfile(_:)), in: profileMenu)
            item.representedObject = key
            item.state = key == model.state.selectedProfileID ? .on : .off
        }
        let selected = model.cascade.enabled ? "Автопереключение" : model.selectedServer?.name ?? "Нет серверов"
        let serverMenu = submenu("Сервер: " + selected, enabled: !model.busy && !model.servers.isEmpty)
        let automatic = command("Автопереключение", #selector(chooseAutomatic), in: serverMenu, enabled: model.servers.count >= 2)
        automatic.state = model.cascade.enabled ? .on : .off
        automatic.toolTip = model.reserveStatus
        serverMenu.addItem(.separator())
        for server in model.servers {
            let title = serverTitle(server, probe: model.probes.results[server.id])
            let item = command(title, #selector(chooseServer(_:)), in: serverMenu)
            item.representedObject = server.id
            item.state = !model.cascade.enabled && model.selectedServer?.id == server.id ? .on : .off
        }
        if let message = desktop?.failure ?? model.state.error ?? model.notice, !message.isEmpty {
            command(message, nil, in: menu, enabled: false)
        }
        menu.addItem(.separator())
        command("Открыть V2DPI", #selector(openFromMenu), in: menu)
        command("Вставить ссылку", #selector(pasteFromMenu), in: menu, enabled: !model.busy, key: "v")
        if let version = updates.availableVersion {
            updateMenuItem = command(updates.progress?.title ?? "Обновить " + version,
                                     #selector(updateFromMenu), in: menu, enabled: !updates.downloading)
        }
        menu.addItem(.separator())
        command("Выйти", #selector(NSApplication.terminate(_:)), in: menu, key: "q").target = NSApp
    }

    @objc private func toggleProxy() { model?.isConnected.toggle() }
    @objc private func openFromMenu() { showManagement() }
    @objc private func updateFromMenu() { updates.activate(); showManagement() }
    @objc private func pasteFromMenu() {
        guard let model, !model.busy else { return }
        showManagement(.servers)
        importClipboard(model)
    }
    @objc private func chooseProfile(_ item: NSMenuItem) {
        guard let model, !model.busy, let key = item.representedObject as? String else { return }
        if let entry = model.catalog.profiles.first(where: { $0.key == key }) { model.useRecommended(entry) }
        else { model.selectConfiguration(key) }
    }
    @objc private func chooseServer(_ item: NSMenuItem) {
        guard let model, !model.busy, let id = item.representedObject as? String,
              let server = model.servers.first(where: { $0.id == id }) else { return }
        model.choose(server)
    }
    @objc private func chooseAutomatic() {
        guard let model, !model.busy, !model.cascade.enabled, model.servers.count >= 2 else { return }
        Task {
            do { try await model.setAutoSwitch(true) }
            catch { model.notice = error.localizedDescription }
        }
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        desktop?.close()
        finder.stop()
        guard let model else { return .terminateNow }
        updates.stopChecking()
        model.shutdown {
            sender.reply(toApplicationShouldTerminate: true)
        }
        return .terminateLater
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        showManagement()
        return true
    }
}

private func menuLabel(_ title: String, font: NSFont, width: CGFloat, keepEnding: Bool) -> String {
    func fits(_ text: String) -> Bool {
        (text as NSString).size(withAttributes: [.font: font]).width <= width
    }
    guard !fits(title) else { return title }
    let characters = Array(title)
    func shortened(keeping count: Int) -> String {
        let tail = keepEnding ? count / 2 : 0
        return String(characters.prefix(count - tail)) + "…" + String(characters.suffix(tail))
    }
    var low = 0
    var high = characters.count - 1
    while low < high {
        let middle = (low + high + 1) / 2
        if fits(shortened(keeping: middle)) { low = middle }
        else { high = middle - 1 }
    }
    return shortened(keeping: low)
}

private func serverTitle(_ server: ProxyServer, probe: ServerProbeResult?) -> String {
    switch probe {
    case .success(let ms): return "\(server.name) · \(ms) мс"
    case .failure: return "\(server.name) · Ошибка"
    case .checking: return "\(server.name) · Проверка…"
    case nil: return server.name
    }
}
