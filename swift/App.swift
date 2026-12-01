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
final class AppDelegate: NSObject, NSApplicationDelegate {
    private var model: ProxyModel?
    private let updates = AppUpdates()
    private var statusItem: NSStatusItem?
    private let panel = NSPopover()

    private var pasteMonitor: Any?
    private var managerWindow: NSWindow?
    private let finder = FinderModel()
    private let navigation = ManagementNavigation()

    func showSettings() { showManagement(.settings) }

    private func showManagement(_ destination: ManagementPage? = nil) {
        guard let model else { return }
        panel.performClose(nil)
        model.refreshServers()
        finder.load()
        if let destination { navigation.page = destination }
        if managerWindow == nil {
            let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 980, height: 690),
                                  styleMask: [.titled, .closable, .miniaturizable, .resizable],
                                  backing: .buffered, defer: false)
            window.title = "V2DPI"
            let minimum = NSSize(width: 760, height: 480)
            let content = NSHostingView(rootView: ThemedContent(window: window) { [navigation, finder, updates] in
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
        NSApp.setActivationPolicy(.accessory)
        if let id = Bundle.main.bundleIdentifier,
           let existing = NSRunningApplication.runningApplications(withBundleIdentifier: id)
            .first(where: { $0.processIdentifier != ProcessInfo.processInfo.processIdentifier }) {
            existing.activate(options: [])
            NSApp.terminate(nil)
            return
        }
        // Start the saved proxy session on launch, even before opening the menu.
        let model = ProxyModel()
        self.model = model
        pasteMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            self?.handlePaste(event) == true ? nil : event
        }
        updates.start()
        panel.behavior = .transient
        panel.animates = false
        panel.contentViewController = NSHostingController(rootView:
            ProxyPanel(model: model, updates: updates, openManagement: { [weak self] in self?.showManagement() })
                .environment(\.usesSystemMenuStyle, true)
        )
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
        button.target = self
        button.action = #selector(togglePanel(_:))
    }

    private func handlePaste(_ event: NSEvent) -> Bool {
        let modifiers = event.modifierFlags.intersection([.command, .control, .shift, .option])
        guard modifiers == .control || modifiers == .command,
              let key = event.characters(byApplyingModifiers: [])?.lowercased(),
              key == "v" || (event.keyCode == 9 && !key.utf8.allSatisfy { $0 < 128 }),
              let window = NSApp.keyWindow, event.window == nil || event.window === window,
              let model else { return false }
        let inPanel = panel.isShown && panel.contentViewController?.view.window === window
        guard window === managerWindow || inPanel || (window.sheetParent != nil && window.sheetParent === managerWindow)
            else { return false }
        if let editor = window.firstResponder as? NSTextView, editor.isEditable {
            if modifiers == .command { return false }
            editor.paste(nil)
            return true
        }
        guard window.sheetParent == nil, window.attachedSheet == nil else { return false }
        guard !event.isARepeat else { return true }

        if inPanel { showManagement(.servers) } else { navigation.page = .servers }
        let clipboard = NSPasteboard.general
        guard let source = clipboard.string(forType: .URL) ?? clipboard.string(forType: .string) else {
            model.notice = "Скопируйте ссылку на подписку"
            return true
        }
        Task {
            do {
                try await model.importSubscription(source)
            } catch {
                model.notice = error.localizedDescription
            }
        }
        return true
    }

    @objc private func togglePanel(_ button: NSStatusBarButton) {
        if panel.isShown {
            let window = panel.contentViewController?.view.window
            let visibleHere = window?.isVisible == true && window?.isOnActiveSpace == true
            panel.close()
            if visibleHere { return }
        }
        NSApp.activate()
        panel.show(relativeTo: button.bounds, of: button, preferredEdge: .minY)
        panel.contentViewController?.view.window?.makeKey()
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        if let pasteMonitor { NSEvent.removeMonitor(pasteMonitor) }
        finder.stop()
        guard let model else { return .terminateNow }
        updates.stopChecking()
        model.shutdown {
            self.updates.finishRequestedRestart()
            sender.reply(toApplicationShouldTerminate: true)
        }
        return .terminateLater
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        showManagement()
        return true
    }
}

struct ProxyPanel: View {
    @ObservedObject var model: ProxyModel
    @ObservedObject private var updates: AppUpdates
    var openManagement: () -> Void

    init(model: ProxyModel, updates: AppUpdates, openManagement: @escaping () -> Void) {
        self.model = model
        self.updates = updates
        self.openManagement = openManagement
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("V2DPI").font(.system(size: 14, weight: .semibold))
                if let version = updates.installedVersion {
                    Text(version).font(.caption).foregroundStyle(.secondary)
                        .accessibilityLabel("Версия \(version)")
                }
                Spacer()
                if model.working {
                    ProgressView().controlSize(.small).scaleEffect(0.75)
                        .frame(width: 16, height: 16).accessibilityLabel("Изменение состояния")
                }
                Toggle("Включить", isOn: Binding(get: { model.state.enabled }, set: { _ in model.toggle() }))
                    .labelsHidden().toggleStyle(.switch).controlSize(.small).disabled(model.working).allowsHitTesting(!model.busy)
                    .accessibilityLabel(model.state.enabled ? "Выключить прокси" : "Включить прокси")
            }
            if !model.state.configurations.isEmpty || !model.catalog.profiles.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Профиль").font(.caption).foregroundStyle(.secondary)
                    ProfileMenu(model: model)
                }
            }
            VStack(alignment: .leading, spacing: 4) {
                Text("Сервер").font(.caption).foregroundStyle(.secondary)
                ServerMenu(model: model)
            }
            if let message = model.state.error ?? model.notice {
                Text(message).font(.system(size: 11)).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            }
            Divider()
            VStack(spacing: 0) {
                Button(action: openManagement) {
                    Text("Открыть V2DPI").frame(maxWidth: .infinity, alignment: .leading)
                }
                if let version = updates.availableVersion {
                    Button(action: updates.activate) {
                        HStack(spacing: 6) {
                            if updates.downloading { ProgressView().controlSize(.small) }
                            Text(updates.downloading ? "Загрузка и проверка \(version)…" : "Обновить до \(version)")
                        }.frame(maxWidth: .infinity, alignment: .leading)
                    }.disabled(updates.downloading)
                }
                Button { NSApp.terminate(nil) } label: {
                    Text("Выйти").frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            .buttonStyle(MenuRowStyle())
            .padding(.horizontal, -6)
            .padding(.vertical, -4)
        }
        .padding(12).frame(width: 300)
        .onAppear { model.refreshServers() }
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
                    Text(serverTitle(server)).tag(Optional(server.id))
                }
            }.pickerStyle(.inline).labelsHidden()
        }
        .disabled(model.working || model.servers.isEmpty).allowsHitTesting(!model.busy)
        .help(model.cascade.enabled ? model.reserveStatus : name)
    }

    private func serverTitle(_ server: ProxyServer) -> String {
        switch probes.results[server.id] {
        case .success(let ms): return "\(server.name) · \(ms) мс"
        case .failure: return "\(server.name) · Ошибка"
        case .checking: return "\(server.name) · Проверка…"
        case nil: return server.name
        }
    }

}

private struct MenuRowStyle: ButtonStyle {
    @Environment(\.isEnabled) private var enabled
    @State private var hovered = false

    func makeBody(configuration: Configuration) -> some View {
        let highlighted = enabled && (configuration.isPressed || hovered)
        return configuration.label
            .foregroundStyle(highlighted ? Color(nsColor: .selectedMenuItemTextColor) : .primary)
            .font(.system(size: 13))
            .padding(.horizontal, 6).padding(.vertical, 6)
            .contentShape(Rectangle())
            .background {
                RoundedRectangle(cornerRadius: 5)
                    .fill(highlighted ? Color(nsColor: .selectedContentBackgroundColor) : .clear)
            }
            .onHover { hovered = $0 }
    }
}

private enum ManagementPage: String, CaseIterable {
    case servers = "Серверы"
    case profiles = "Профили"
    case search = "Параметры поиска"
    case settings = "Настройки"


}

private final class ManagementNavigation: ObservableObject {
    @Published var page = ManagementPage.servers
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

private extension EnvironmentValues {
    @Entry var usesSystemMenuStyle = false
}

private struct SelectionMenu<Options: View>: View {
    @Environment(\.interfacePalette) private var palette
    @Environment(\.usesSystemMenuStyle) private var usesSystemStyle
    let title: String
    let name: String
    let switching: Bool
    @State private var showProgress = false
    @ViewBuilder var options: () -> Options

    var body: some View {
        Group {
            if usesSystemStyle {
                systemMenu
            } else {
                labeledMenu
            }
        }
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

    @ViewBuilder private var systemMenu: some View {
        #if compiler(>=6.2)
        if #available(macOS 26, *) {
            Menu { options() } label: {
                HStack(spacing: 4) {
                    Text(name).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                    if switching && showProgress { selectionSpinner }
                }
            }.menuStyle(.button).buttonSizing(.flexible)
        } else {
            labeledMenu
        }
        #else
        labeledMenu
        #endif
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
            .foregroundStyle(usesSystemStyle ? Color.primary : palette.ink)
            .padding(.horizontal, 8).frame(height: 28)
            .background(usesSystemStyle ? Color(nsColor: .controlColor) : palette.selection, in: RoundedRectangle(cornerRadius: 6))
            .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(usesSystemStyle ? Color(nsColor: .separatorColor) : palette.ink.opacity(0.26)))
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
            Button { model.toggle() } label: {
                VStack(spacing: 10) {
                    if model.working {
                        ProgressView().controlSize(.regular).frame(height: 32)
                    } else {
                        Image(systemName: "power").font(.system(size: 32, weight: .medium))
                            .foregroundStyle(model.state.enabled ? palette.accent : palette.ink)
                    }
                    Text(model.working ? "Подождите…" : model.state.enabled ? "Отключить" : "Подключить")
                        .font(.system(size: 13, weight: .medium))
                }
                .frame(width: 132, height: 132)
                .background(palette.surface, in: Circle())
                .overlay(Circle().strokeBorder(model.state.enabled ? palette.accent : palette.ink.opacity(0.20),
                                               lineWidth: model.state.enabled ? 2 : 1))
                .padding(6).background(palette.selection, in: Circle())
                .contentShape(Circle())
            }
            .buttonStyle(.plain).disabled(model.working).allowsHitTesting(!model.busy)
            .accessibilityLabel(model.state.enabled ? "Отключить" : "Подключить")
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
                case .profiles: ProfileManager(model: model)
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
    @ObservedObject var model: ProxyModel
    @ObservedObject var updates: AppUpdates
    @State private var port = ""
    @State private var portError: String?
    @State private var showUpdateError = false
    @FocusState private var editingPort: Bool
    @State private var error: String?
    @Environment(\.interfacePalette) private var palette
    @Environment(\.colorScheme) private var scheme
    @AppStorage("lightPreset") private var lightPreset = "codex"
    @AppStorage("darkPreset") private var darkPreset = "codex"
    @AppStorage(AppTheme.key) private var theme = AppTheme.system
    @State private var loginStatus: SMAppService.Status = .notRegistered

    private func setAutostart(_ enabled: Bool) {
        error = nil
        let service = SMAppService.mainApp
        do {
            if enabled {
                if service.status != .enabled && service.status != .requiresApproval { try service.register() }
            } else if service.status == .enabled || service.status == .requiresApproval {
                try service.unregister()
            }
        } catch { self.error = "Не удалось изменить автозапуск: " + error.localizedDescription }
        loginStatus = service.status
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                appearanceSection
                Divider()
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

    private var appearanceSection: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Оформление").font(.headline)
            HStack {
                Text("Тема")
                Spacer()
                HStack(spacing: 2) {
                    ForEach(AppTheme.allCases, id: \.self) { choice in
                        let selected = theme == choice
                        Button {
                            theme = choice
                        } label: {
                            Text(choice.title).font(.system(size: 12, weight: .medium))
                                .foregroundStyle(selected ? palette.surface : palette.ink)
                                .padding(.horizontal, 9).frame(height: 25)
                                .background(selected ? palette.ink : Color.clear,
                                            in: RoundedRectangle(cornerRadius: 5))
                                .contentShape(Rectangle())
                        }.buttonStyle(.plain).accessibilityAddTraits(selected ? .isSelected : [])
                    }
                }.padding(3).fixedSize()
                    .background(palette.selection, in: RoundedRectangle(cornerRadius: 7))
                    .accessibilityElement(children: .contain).accessibilityLabel("Тема")
            }
            HStack {
                Text("Палитра")
                Spacer()
                PalettePicker(selection: scheme == .dark ? $darkPreset : $lightPreset)
            }
        }
    }

    private var applicationSection: some View {
        VStack(alignment: .leading, spacing: 12) {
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
            if let version = updates.availableVersion {
                Menu {
                    Button("Проверить обновления", action: updates.check)
                } label: {
                    ZStack {
                        Text("Обновить до \(version)").hidden()
                        Text(updates.downloading ? "Загрузка…" : updates.checkStatus == .checking ? "Проверка…" : "Обновить до \(version)")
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
