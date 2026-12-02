import SwiftUI
import AppKit
import Combine
import ServiceManagement

@main
struct ZapretLocalApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate

    var body: some Scene {
        Settings { EmptyView() }
        .commands {
            CommandGroup(replacing: .appSettings) {
                Button("Настройки…", action: delegate.showSettings)
                    .keyboardShortcut(",", modifiers: .command)
            }
        }
    }
}

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate, NSMenuDelegate {
    private var model: ProxyModel?
    private let updates = AppUpdates()
    private var statusItem: NSStatusItem?
    private weak var updateMenuItem: NSMenuItem?
    private var progressObserver: AnyCancellable?

    private var pasteMonitor: Any?
    private var managerWindow: NSWindow?
    private var desktop: ManagementDesktop?
    private let finder = FinderModel()
    private let navigation = ManagementNavigation()

    func showSettings() { showManagement(.settings) }

    private func showManagement(_ destination: ManagementPage? = nil) {
        guard let model else { return }
        model.refreshServers()
        finder.load()
        if desktop == nil {
            desktop = ManagementDesktop(model: model, finder: finder, updates: updates, openNative: { [weak self] page in
                self?.showNativeManagement(page)
            })
        }
        do {
            try desktop?.show(destination)
        } catch {
            model.notice = "Не удалось открыть интерфейс V2DPI: " + error.localizedDescription
            showNativeManagement(destination)
        }
    }

    private func showNativeManagement(_ destination: ManagementPage?) {
        guard let model else { return }
        finder.load()
        if let destination { navigation.page = destination }
        if managerWindow == nil {
            let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 980, height: 690),
                                  styleMask: [.titled, .closable, .miniaturizable, .resizable],
                                  backing: .buffered, defer: false)
            window.title = "V2DPI"
            let minimum = NSSize(width: 760, height: 480)
            let content = NSHostingView(rootView: ThemedContent { [navigation, finder, updates] in
                ManagementView(navigation: navigation, model: model, finder: finder, updates: updates)
            }.frame(minWidth: minimum.width, minHeight: minimum.height))
            content.sizingOptions = [.minSize]
            window.contentView = content
            window.contentMinSize = minimum
            window.setFrameAutosaveName("V2DPI Management")
            if window.setFrameUsingName("V2DPI Management") {
                let restored = window.contentRect(forFrameRect: window.frame).size
                if restored.width < minimum.width || restored.height < minimum.height {
                    window.setContentSize(NSSize(width: max(restored.width, minimum.width),
                                                 height: max(restored.height, minimum.height)))
                }
            } else {
                window.center()
            }
            window.isReleasedWhenClosed = false
            managerWindow = window
        }
        NSApp.activate(ignoringOtherApps: true)
        managerWindow?.makeKeyAndOrderFront(nil)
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
        pasteMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            self?.handlePaste(event) == true ? nil : event
        }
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

    private func handlePaste(_ event: NSEvent) -> Bool {
        let modifiers = event.modifierFlags.intersection([.command, .control, .shift, .option])
        guard modifiers == .control || modifiers == .command,
              let key = event.characters(byApplyingModifiers: [])?.lowercased(),
              key == "v" || (event.keyCode == 9 && !key.utf8.allSatisfy { $0 < 128 }),
              let window = NSApp.keyWindow, event.window == nil || event.window === window,
              let model else { return false }
        guard window === managerWindow || (window.sheetParent != nil && window.sheetParent === managerWindow)
            else { return false }
        if let editor = window.firstResponder as? NSTextView, editor.isEditable {
            if modifiers == .command { return false }
            editor.paste(nil)
            return true
        }
        guard !event.isARepeat else { return true }
        if let request = navigation.profileImport, window.attachedSheet == nil {
            request.paste()
            return true
        }
        guard window.sheetParent == nil, window.attachedSheet == nil else { return false }
        if NativeProfileImport.clipboardHasProfile {
            let request = NativeProfileImport()
            request.paste()
            navigation.page = .profiles
            navigation.profileImport = request
            return true
        }

        navigation.page = .servers
        importClipboard(model)
        return true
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
        let profiles = model.catalog.profiles.map { ($0.key, $0.document.name) }
            + model.personalConfigurations.map { ($0.key, $0.name) }
        let profileName = profiles.first { $0.0 == model.state.selectedProfileID }?.1 ?? "Выбрать профиль"
        let profileMenu = submenu("Профиль: " + profileName, enabled: !model.busy && !profiles.isEmpty)
        for (key, name) in profiles {
            let item = command(name, #selector(chooseProfile(_:)), in: profileMenu)
            item.representedObject = key
            item.state = key == model.state.selectedProfileID ? .on : .off
        }
        let selected = model.cascade.enabled ? "Автовыбор" : model.selectedServer?.name ?? "Нет серверов"
        let serverMenu = submenu("Сервер: " + selected, enabled: !model.busy && !model.servers.isEmpty)
        let automatic = command("Автовыбор", #selector(chooseAutomatic), in: serverMenu, enabled: model.servers.count >= 2)
        automatic.state = model.cascade.enabled ? .on : .off
        automatic.toolTip = model.reserveStatus
        serverMenu.addItem(.separator())
        for server in model.servers {
            let title = serverTitle(server, probe: model.probes.results[server.id])
            let item = command(title, #selector(chooseServer(_:)), in: serverMenu)
            item.representedObject = server.id
            item.state = !model.cascade.enabled && model.selectedServer?.id == server.id ? .on : .off
        }
        if let message = model.state.error ?? model.notice, !message.isEmpty {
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
    @objc private func updateFromMenu() { showManagement(.settings); updates.activate() }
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
        if let pasteMonitor { NSEvent.removeMonitor(pasteMonitor) }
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

private struct ServerMenu: View {
    @ObservedObject var model: ProxyModel
    @ObservedObject private var probes: ServerProbes

    init(model: ProxyModel) {
        self.model = model
        self.probes = model.probes
    }

    var body: some View {
        let name = model.cascade.enabled ? "Автовыбор" : model.selectedServer?.name ?? "Нет серверов"
        return SelectionMenu(title: "Сервер", name: name, switching: model.operation == .switchingServer) {
            Picker("Сервер", selection: Binding<String?>(
                get: { model.cascade.enabled ? nil : model.selectedServer?.id },
                set: { id in
                    if let id, let server = model.servers.first(where: { $0.id == id }) {
                        model.choose(server)
                    } else if id == nil, !model.cascade.enabled, model.servers.count >= 2 {
                        Task {
                            do { try await model.setAutoSwitch(true) }
                            catch { model.notice = error.localizedDescription }
                        }
                    }
                }
            )) {
                Text("Автовыбор").tag(String?.none).disabled(model.servers.count < 2)
                ForEach(model.servers) { server in
                    Text(serverTitle(server, probe: probes.results[server.id])).tag(Optional(server.id))
                }
            }.pickerStyle(.inline).labelsHidden()
        }
        .disabled(model.working || model.servers.isEmpty).allowsHitTesting(!model.busy)
        .help(model.cascade.enabled ? model.reserveStatus : name)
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

private final class ManagementNavigation: ObservableObject {
    @Published var page = ManagementPage.servers
    @Published var profileImport: NativeProfileImport?
}

private struct ProfileMenu: View {
    @ObservedObject var model: ProxyModel

    var body: some View {
        let name = model.state.configurations.first { $0.key == model.state.selectedProfileID }?.name ?? "Выбрать профиль"
        SelectionMenu(title: "Профиль", name: name, switching: model.operation == .switchingProfile) {
            Picker("Профиль", selection: Binding(get: { model.state.selectedProfileID },
                set: { key in
                    guard let key else { return }
                    if let entry = model.catalog.profiles.first(where: { $0.key == key }) { model.useRecommended(entry) }
                    else { model.selectConfiguration(key) }
                })) {
                if model.state.selectedProfileID == nil { Text("Выбрать профиль").tag(String?.none) }
                ForEach(model.catalog.profiles) { Text($0.document.name).tag(Optional($0.key)) }
                ForEach(model.personalConfigurations) { Text($0.name).tag(Optional($0.key)) }
            }.pickerStyle(.inline).labelsHidden()
        }.disabled(model.working).allowsHitTesting(!model.busy)
    }
}

private struct SelectionMenu<Options: View>: View {
    @Environment(\.interfacePalette) private var palette
    let title: String
    let name: String
    let switching: Bool
    @State private var showProgress = false
    @ViewBuilder var options: () -> Options

    var body: some View {
        labeledMenu
        .task(id: switching) {
            showProgress = false
            guard switching else { return }
            do { try await Task.sleep(for: .milliseconds(250)) } catch { return }
            showProgress = true
        }
        .accessibilityLabel(title).accessibilityValue(switching && showProgress ? "Переключение…" : name).help(name)
    }

    private var selectionSpinner: some View {
        ProgressView().controlSize(.mini).frame(width: 12, height: 12)
    }

    private var labeledMenu: some View {
        Menu {
            options()
        } label: {
            HStack(spacing: 6) {
                Text(name).lineLimit(1).truncationMode(.tail).frame(maxWidth: .infinity, alignment: .leading)
                Group {
                    if switching && showProgress { selectionSpinner }
                    else { Image(systemName: "chevron.down").font(.system(size: 9, weight: .semibold)) }
                }.frame(width: 12, height: 12).accessibilityHidden(true)
            }
            .foregroundStyle(palette.ink)
            .padding(.horizontal, 8).frame(height: 28)
            .background(palette.selection, in: RoundedRectangle(cornerRadius: 6))
            .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(palette.ink.opacity(0.26)))
            .accessibilityElement(children: .combine)
        }.menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden)
    }
}

private struct ManagementView: View {
    @Environment(\.interfacePalette) private var palette
    @ObservedObject var navigation: ManagementNavigation
    @ObservedObject var model: ProxyModel
    @ObservedObject var finder: FinderModel
    @ObservedObject var updates: AppUpdates

    private var mainPage: ManagementPage {
        switch navigation.page {
        case .search: return .servers
        default: return navigation.page
        }
    }

    var body: some View {
        GeometryReader { area in
            let panelWidth = (area.size.width * 0.42).rounded()
            HStack(spacing: 0) {
                content
                    .environment(\.managementSize, CGSize(width: area.size.width - panelWidth - 1, height: area.size.height))
                Divider()
                connectionPanel.frame(width: panelWidth)
            }
        }
    }

    private var connectionPanel: some View {
        VStack(spacing: 0) {
            Spacer()
            Button { model.isConnected.toggle() } label: {
                VStack(spacing: 10) {
                    if model.working {
                        ProgressView().controlSize(.regular).frame(height: 32)
                    } else {
                        Image(systemName: "power").font(.system(size: 32, weight: .medium))
                            .foregroundStyle(model.isConnected ? palette.accent : palette.ink)
                    }
                    Text(model.working ? "Подождите…" : model.isConnected ? "Отключить" : "Подключить")
                        .font(.system(size: 13, weight: .medium))
                }
                .frame(width: 132, height: 132)
                .background(palette.surface, in: Circle())
                .overlay(Circle().strokeBorder(model.isConnected ? palette.accent : palette.ink.opacity(0.20),
                                               lineWidth: model.isConnected ? 2 : 1))
                .padding(6).background(palette.selection, in: Circle())
                .contentShape(Circle())
            }
            .buttonStyle(.plain).disabled(model.working).allowsHitTesting(!model.busy)
            .accessibilityLabel(model.isConnected ? "Отключить" : "Подключить")
            Spacer()
            VStack(alignment: .leading, spacing: 14) {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Сервер").font(.callout).foregroundStyle(.secondary)
                    ServerMenu(model: model)
                }
                VStack(alignment: .leading, spacing: 6) {
                    Text("Профиль").font(.callout).foregroundStyle(.secondary)
                    ProfileMenu(model: model)
                }
            }.padding(.horizontal, 22).padding(.bottom, 28)
        }.frame(maxWidth: .infinity, maxHeight: .infinity).background(palette.surface)
    }

    private var tabs: some View {
        HStack(spacing: 4) {
            ForEach([ManagementPage.servers, .profiles, .settings], id: \.self) { page in
                let selected = mainPage == page
                Button { navigation.page = page } label: {
                    Text(page.rawValue)
                        .font(.system(size: 13, weight: .medium)).lineLimit(1)
                        .padding(.horizontal, 12).frame(height: 30)
                        .foregroundStyle(selected ? palette.ink : Color.secondary)
                        .background(selected ? palette.selection : Color.clear, in: RoundedRectangle(cornerRadius: 7))
                        .contentShape(Rectangle())
                }.buttonStyle(.plain).accessibilityAddTraits(selected ? .isSelected : [])
            }
            Spacer(minLength: 0)
        }.padding(.horizontal, 14).frame(height: 54).background(palette.surface)
    }

    private var content: some View {
        VStack(spacing: 0) {
            tabs
            Divider()
            VStack(alignment: .leading, spacing: navigation.page == .settings ? 24 : 8) {
                if navigation.page == .settings || navigation.page == .search {
                    HStack(spacing: 12) {
                        if mainPage == .servers {
                            Button { navigation.page = .servers } label: { Image(systemName: "chevron.left") }
                                .accessibilityLabel("Назад к серверам").help("Назад к серверам")
                        }
                        Text(navigation.page.rawValue).font(.system(size: 25, weight: .semibold))
                            .accessibilityAddTraits(.isHeader)
                    }.accessibilityElement(children: .contain)
                }
                switch navigation.page {
                case .servers:
                    ServerManager(model: model, finder: finder) { navigation.page = .search }
                case .profiles: ProfileManager(model: model, importing: $navigation.profileImport)
                case .search: FinderSettingsView(finder: finder)
                case .settings: GeneralSettingsView(model: model, updates: updates)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                }
            }
            .padding(.horizontal, 20).padding(.top, 16).padding(.bottom, 12)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .background(palette.canvas)
        }
    }

}

@MainActor
private struct GeneralSettingsView: View {
    @ObservedObject private var appearance = AppearanceSettings.shared
    @ObservedObject var model: ProxyModel
    @ObservedObject var updates: AppUpdates
    @State private var port = ""
    @State private var portError: String?
    @State private var showUpdateError = false
    @FocusState private var editingPort: Bool
    @State private var error: String?
    @Environment(\.interfacePalette) private var palette
    @State private var loginStatus: SMAppService.Status = .notRegistered

    private func setAutostart(_ enabled: Bool) {
        error = nil
        Task {
            do { try await AppLogin.setEnabled(enabled) }
            catch { self.error = "Не удалось изменить автозапуск: " + error.localizedDescription }
            loginStatus = SMAppService.mainApp.status
        }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                applicationSection
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .onAppear { port = String(model.state.port); loginStatus = SMAppService.mainApp.status }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            loginStatus = SMAppService.mainApp.status
        }
    }

    private var applicationSection: some View {
        VStack(alignment: .leading, spacing: 12) {
            Picker("Тема", selection: $appearance.theme) {
                ForEach(AppTheme.allCases, id: \.self) { Text($0.title).tag($0) }
            }.pickerStyle(.segmented)
            Toggle("Скрывать окно при запуске", isOn: $appearance.hideOnStartup)
                .toggleStyle(.switch).controlSize(.small)
            Toggle("Показывать V2DPI в Dock", isOn: $appearance.showInDock)
                .toggleStyle(.switch).controlSize(.small)
            Divider()
            HStack {
                Text("Автозапуск")
                Spacer()
                Toggle("Автозапуск", isOn: Binding(
                    get: { loginStatus == .enabled || loginStatus == .requiresApproval },
                    set: { value in setAutostart(value) }
                )).labelsHidden().toggleStyle(.switch).controlSize(.small)
                    .help("Запускать V2DPI автоматически при входе в macOS.")
            }
            if loginStatus == .requiresApproval {
                Button("Разрешить автозапуск в macOS…") { SMAppService.openSystemSettingsLoginItems() }
                    .font(.caption)
            }
            Divider()
            HStack {
                Text("Локальный порт")
                Spacer()
                HStack(spacing: 4) {
                    TextField("1024–65535", text: $port)
                        .textFieldStyle(.plain).monospacedDigit().focused($editingPort)
                        .accessibilityLabel("Локальный порт")
                        .onChange(of: port) { _, _ in portError = nil }
                        .onSubmit(savePort)
                        .onExitCommand {
                            port = String(model.state.port)
                            editingPort = false
                        }
                    if port != String(model.state.port) {
                        Button(action: savePort) {
                            Image(systemName: "checkmark").frame(width: 20, height: 20)
                        }.buttonStyle(.borderless).accessibilityLabel("Сохранить порт").help("Сохранить порт")
                    }
                }
                .padding(.horizontal, 8).frame(width: 102, height: 28)
                .background(palette.surface, in: RoundedRectangle(cornerRadius: 6))
                .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(
                    editingPort ? palette.accent : palette.ink.opacity(0.18)).allowsHitTesting(false))
                .disabled(model.working)
            }
            if let message = portError ?? error ?? model.state.error {
                Text(message).foregroundStyle(.red).font(.caption).fixedSize(horizontal: false, vertical: true)
            }
            Divider()
            updatesRow
        }
    }

    private func savePort() {
        guard !model.busy, port != String(model.state.port) else { return }
        guard let value = UInt16(port.trimmingCharacters(in: .whitespacesAndNewlines)) else {
            portError = "Введите номер порта"
            return
        }
        Task {
            await model.setPort(value)
            if model.state.port == value {
                port = String(value)
                editingPort = false
            }
        }
    }

    private var updatesRow: some View {
        HStack(spacing: 8) {
            Text("Обновления")
            if let version = updates.installedVersion {
                Text(verbatim: version).font(.callout.monospacedDigit()).foregroundStyle(.secondary)
                    .accessibilityLabel("Версия \(version)")
            }
            if case .failed(let reason) = updates.checkStatus {
                Button { showUpdateError = true } label: {
                    Image(systemName: "exclamationmark.triangle")
                }.buttonStyle(.borderless).accessibilityLabel("Ошибка проверки")
                    .help(reason).popover(isPresented: $showUpdateError) {
                        Text(reason).textSelection(.enabled).padding(12).frame(maxWidth: 320)
                    }
            }
            Spacer(minLength: 4)
            if let progress = updates.progress {
                Text(progress.title).font(.callout.monospacedDigit())
                if let percent = progress.percent {
                    ProgressView(value: Double(percent), total: 100).frame(width: 55)
                } else { ProgressView().controlSize(.small) }
            } else if let version = updates.availableVersion {
                Menu {
                    Button("Проверить обновления", action: updates.check)
                } label: {
                    ZStack {
                        Text("Обновить до \(version)").hidden()
                        Text(updates.checkStatus == .checking ? "Проверка…" : "Обновить до \(version)")
                    }
                } primaryAction: { updates.activate() }
                .disabled(updates.downloading || updates.checkStatus == .checking)
            } else {
                Button(action: updates.check) {
                    HStack(spacing: 4) {
                        if updates.checkStatus == .checking {
                            ProgressView().controlSize(.mini)
                            Text("Проверка…")
                        } else if updates.checkStatus == .finished {
                            Image(systemName: "checkmark")
                            Text("Актуально")
                        } else {
                            Text("Проверить")
                        }
                    }.frame(width: 92, height: 18)
                }.buttonStyle(.bordered).tint(palette.ink)
                    .disabled(updates.checkStatus == .checking)
                    .accessibilityLabel("Проверить обновления")
                    .help(updates.checkStatus == .finished ? "Установлена последняя версия. Проверить снова" : "Проверить обновления")
            }
        }.frame(maxWidth: .infinity).frame(height: 28)
    }
}
