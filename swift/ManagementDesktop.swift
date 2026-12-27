import AppKit
import CryptoKit
import Darwin
import ServiceManagement
import Foundation

enum ManagementPage: String, CaseIterable {
    case servers = "Серверы"
    case profiles = "Профили"
    case search = "Параметры поиска"
    case settings = "Настройки"

    var desktopID: String {
        switch self {
        case .servers: return "servers"
        case .profiles: return "profiles"
        case .settings: return "settings"
        case .search: return "finder"
        }
    }
}

// The tray owns the live connection. Its management window only receives display data
// and can request the same operations as the native controls.
@MainActor
final class ManagementDesktop {
    private let executable: URL?
    private let model: ProxyModel
    private let updates: AppUpdates
    private let finder: FinderModel
    private let openNative: (ManagementPage) -> Void
    private var process: Process?
    private var input: FileHandle?
    private let writes = DispatchQueue(label: "V2DPI.management.replies")
    private var draft: ProfileConfiguration?
    private var page = ManagementPage.servers

    init(model: ProxyModel, finder: FinderModel, updates: AppUpdates,
         executable: URL? = Bundle.main.executableURL?.deletingLastPathComponent().appendingPathComponent("v2dpi-desktop"),
         openNative: @escaping (ManagementPage) -> Void) {
        self.executable = executable
        self.model = model
        self.updates = updates
        self.finder = finder
        self.openNative = openNative
    }

    func show(_ destination: ManagementPage? = nil) throws {
        if let destination { page = destination }
        if let child = process, child.isRunning, let input {
            try send(["event": destination == nil ? "show" : "navigate", "page": page.desktopID], to: input)
            return
        }
        guard let executable else { throw ProxyError("Не найден исполняемый файл") }
        let child = Process(), requests = Pipe(), replies = Pipe()
        child.executableURL = executable
        child.arguments = ["--native-bridge", "--page", page.desktopID]
        child.standardInput = replies
        child.standardOutput = requests
        let writer = replies.fileHandleForWriting
        guard fcntl(writer.fileDescriptor, F_SETNOSIGPIPE, 1) == 0 else {
            throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
        }
        child.terminationHandler = { [weak self] finished in
            Task { @MainActor in
                guard let self, self.process === finished else { return }
                self.close()
                if finished.terminationStatus != 0 {
                    self.model.notice = "Окно управления неожиданно закрылось"
                    self.openNative(self.page)
                }
            }
        }
        try child.run()
        process = child
        input = writer
        let reader = requests.fileHandleForReading
        Task { [weak self] in
            do {
                for try await line in reader.bytes.lines {
                    guard let self, self.process === child else { break }
                    try await self.respond(to: line, writer: writer)
                }
            } catch {
                guard let self, self.process === child else { return }
                self.close()
                self.model.notice = error.localizedDescription
                self.openNative(self.page)
            }
        }
    }

    func close() {
        let child = process
        process = nil
        draft = nil
        if let writer = input { writes.async { try? writer.close() } }
        input = nil
        if let child, child.isRunning { child.terminate() }
    }

    private func send(_ object: [String: Any], to writer: FileHandle) throws {
        let bytes = try JSONSerialization.data(withJSONObject: object) + Data([10])
        // A busy or closing webview must not block the tray's main thread.
        writes.async { try? writer.write(contentsOf: bytes) }
    }

    private func respond(to line: String, writer: FileHandle) async throws {
        guard let request = try JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: Any],
              let id = request["id"] as? Int else { throw ProxyError("Некорректный запрос окна управления") }
        do {
            switch request["command"] as? String {
            case "probeProton":
                guard let payload = request["payload"] as? [String:Any] else { throw ProxyError("Нет параметров проверки") }
                let data = try JSONSerialization.data(withJSONObject: payload)
                // Keep processing snapshots while the network check is in flight.
                Task {
                    do {
                        let reply = try await model.probeProton(data)
                        guard let result = try JSONSerialization.jsonObject(with: reply) as? [String:Any]
                            else { throw ProxyError("Нет результата проверки") }
                        if let error = result["error"] as? String { throw ProxyError(error) }
                        try send(["id":id, "result":result], to: writer)
                    } catch { try? send(["id":id, "error":error.localizedDescription], to: writer) }
                }
                return
            case "connectionReport":
                try send(["id": id, "result": model.connectionReport(version: updates.installedVersion)], to: writer)
                return
            case "finderOptions":
                var options = try finder.loadedOptions()
                options.speedTest = options.speedTest ?? false
                let object = try JSONSerialization.jsonObject(with: JSONEncoder().encode(options))
                try send(["id": id, "result": object], to: writer)
                return
            case "profileDocument":
                guard let payload = request["payload"] as? [String: Any], let profileID = payload["id"] as? String
                    else { throw ProxyError("Не указан профиль") }
                try send(["id": id, "result": try await profileDocument(profileID)], to: writer)
                return
            case "snapshot": break
            case "action":
                guard let payload = request["payload"] as? [String: Any] else { throw ProxyError("Нет параметров действия") }
                try await perform(payload)
            default: throw ProxyError("Неизвестная команда")
            }
            try send(["id": id, "result": snapshot()], to: writer)
        } catch {
            try send(["id": id, "error": error.localizedDescription], to: writer)
        }
    }

    private func profileDocument(_ id: String) async throws -> String {
        if id.isEmpty {
            guard !model.busy else { throw ProxyError("Дождитесь завершения операции") }
            guard let created = await model.newConfiguration() else {
                throw ProxyError(model.state.error ?? "Не удалось создать профиль")
            }
            draft = created
            return try EditableProfileConfiguration(created).text()
        }
        if let item = model.catalog.profiles.first(where: { $0.key == id }) {
            return try model.documentForSharing(item).text()
        }
        guard let item = model.state.configurations.first(where: { $0.key == id })
            else { throw ProxyError("Профиль не найден") }
        return try EditableProfileConfiguration(item).text()
    }

    private func identifier(_ value: String) -> String {
        Data(SHA256.hash(data: Data(value.utf8))).base64EncodedString()
    }

    private func subscriptionRows() -> [String: [[String: String]]] {
        var groups: [String: [[String: String]]] = [:]
        for server in model.servers {
            if let source = server.subscription {
                groups[source, default: []].append(["id": server.id, "name": server.name])
            }
            for (source, name) in server.otherSubscriptionNames ?? [:] {
                groups[source, default: []].append(["id": server.id, "name": name])
            }
        }
        return groups
    }

    private var updateStatus: String {
        if let progress = updates.progress { return progress.title }
        if case .checking = updates.checkStatus { return "Проверка…" }
        if case let .failed(reason) = updates.checkStatus { return reason }
        if let version = updates.availableVersion { return "Доступна " + version }
        return updates.checkStatus == .finished ? "Актуально" : ""
    }

    private func snapshot() -> [String: Any] {
        let sources = subscriptionRows()
        let groups: [[String: Any]] = sources.keys.sorted().map { source in
            ["id": identifier(source), "name": URLComponents(string: source)?.host ?? "Подписка", "rows": sources[source] ?? []]
        }
        var update: [String: Any] = ["version": updates.installedVersion ?? "", "status": updateStatus,
                                     "available": updates.availableVersion != nil,
                                     "busy": updates.downloading || updates.checkStatus == .checking]
        update["nextVersion"] = updates.availableVersion
        switch updates.progress {
        case let .receiving(received, total):
            update["phase"] = "download"
            update["received"] = received
            update["total"] = total
        case .preparing: update["phase"] = "download"
        case .verifying: update["phase"] = "verify"
        case .installing: update["phase"] = "install"
        case nil: break
        }
        let servers = model.servers.map { server -> [String: Any] in
            var row: [String: Any] = ["id": server.id, "name": server.name, "address": server.endpointLabel ?? ""]
            if let source = server.subscription {
                row["groupId"] = identifier(source)
                row["group"] = URLComponents(string: source)?.host ?? "Подписка"
            }
            switch model.probes.results[server.id] {
            case .success(let latency): row["latency"] = latency
            case .failure: row["probe"] = "failed"
            case .checking: row["probe"] = "checking"
            case nil: break
            }
            return row
        }
        let profiles: [[String: Any]] = model.catalog.profiles.map {
            ["id": $0.key, "name": "Встроенный профиль", "recommended": true]
        } + model.personalConfigurations.map {
            ["id": $0.key, "name": $0.name, "detail": "Свой профиль", "recommended": false]
        }
        let routes = model.catalog.profiles.first?.routes.flatMap { try? JSONSerialization.jsonObject(with: JSONEncoder().encode($0)) }
        let knownServers = finder.report.servers.isEmpty ? [] : Set(model.servers.compactMap(\.identity))
        let finderRows: [[String: Any]] = finder.report.servers.map { server in
            let identity = (try? ProxyServer.fromLink(server.uri))?.identity
            return ["id": identifier(server.uri), "name": server.name, "detail": "\(server.country) · \(server.latencyMs) мс",
                    "saved": identity.map(knownServers.contains) ?? false]
        }
        let finderState: [String: Any] = [
            "running": finder.running, "hasSources": finder.options.hasActiveSources, "phase": finder.report.phase, "tested": finder.report.tested,
            "candidates": finder.report.candidates, "found": finder.report.servers.count, "results": finderRows,
            "message": [finder.report.error, finder.message, finder.report.publication].filter { !$0.isEmpty }.joined(separator: " · "),
        ]
        let selectedServer: String? = model.cascade.enabled ? model.activeReserveID : model.selectedServer?.id
        let notice: String? = model.state.error ?? model.notice
        let loginStatus = SMAppService.mainApp.status
        return [
            "theme": AppearanceSettings.shared.theme.rawValue, "hideOnStartup": AppearanceSettings.shared.hideOnStartup,
            "showInDock": AppearanceSettings.shared.showInDock,
            "connectionReport": true, "proton": model.state.proton as Any,
            "port": model.state.port, "autostart": loginStatus == .enabled || loginStatus == .requiresApproval,
            "servers": servers, "profiles": profiles, "routes": routes as Any, "finder": finderState,
            "telegramAuto": model.catalog.profiles.first?.telegramAuto as Any,
            "catalogUpdate": ["available": model.catalogUpdateAvailable, "busy": model.catalogChecking,
                              "error": model.catalogError as Any],
            "refreshingGroup": model.refreshingSubscription.map(identifier) as Any,
            "refreshedUntil": Dictionary(uniqueKeysWithValues: model.subscriptionChecksUntil.map {
                (identifier($0.key), Int64($0.value.timeIntervalSince1970 * 1000))
            }),
            "selectedServer": selectedServer as Any,
            "needsVless": model.state.selection.usesVless,
            "selectedProfile": model.state.selectedProfileID as Any,
            "youtubeStatus": model.state.youtubeStatus.flatMap { try? JSONSerialization.jsonObject(with: JSONEncoder().encode($0)) } as Any,
            "youtubeExclusions": model.state.youtubeExclusions,
            "enabled": model.isConnected, "busy": model.busy, "checking": model.probes.isChecking,
            "auto": model.cascade.enabled, "groups": groups, "priority": model.priorityServers.map(\.id), "update": update, "notice": notice as Any,
        ]
    }

    private func perform(_ action: [String: Any]) async throws {
        func string(_ key: String) throws -> String {
            guard let value = action[key] as? String else { throw ProxyError("Некорректный параметр " + key) }
            return value
        }
        func server() throws -> ProxyServer {
            let id = try string("id")
            guard let found = model.servers.first(where: { $0.id == id }) else { throw ProxyError("Сервер уже удалён") }
            return found
        }
        let type = try string("type")
        switch type {
        case "setTheme":
            guard let theme = AppTheme(rawValue: try string("theme")) else { throw ProxyError("Неизвестная тема") }
            AppearanceSettings.shared.theme = theme
        case "setHideOnStartup":
            guard let hidden = action["enabled"] as? Bool else { throw ProxyError("Не указан режим окна") }
            AppearanceSettings.shared.hideOnStartup = hidden
        case "setShowInDock":
            guard let enabled = action["enabled"] as? Bool else { throw ProxyError("Не указан режим Dock") }
            AppearanceSettings.shared.showInDock = enabled
        case "openNative":
            let id = try string("page")
            guard let destination = ManagementPage.allCases.first(where: { $0.desktopID == id }) else { throw ProxyError("Неизвестный раздел") }
            openNative(destination)
        case "saveFinderOptions":
            guard let object = action["options"] as? [String: Any] else { throw ProxyError("Не указаны параметры поиска") }
            let options = try JSONDecoder().decode(FinderOptions.self, from: JSONSerialization.data(withJSONObject: object))
            try finder.replaceOptions(options)
        case "copyFound":
            let id = try string("id")
            guard let server = finder.report.servers.first(where: { identifier($0.uri) == id }) else {
                throw ProxyError("Результаты поиска изменились")
            }
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(server.uri, forType: .string)
        case "copySubscription":
            let options = try finder.loadedOptions()
            let base = options.worker.trimmingCharacters(in: CharacterSet(charactersIn: "/ "))
            guard base.hasPrefix("https://"), options.readToken.count == 43 else {
                throw ProxyError("Укажите HTTPS-адрес Worker и ключ чтения")
            }
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(base + "/s/" + options.readToken, forType: .string)
        case "checkUpdate": updates.check()
        case "installUpdate": updates.activate()
        case "checkGroup", "refreshGroup":
            let id = try string("id")
            if type == "checkGroup", id.isEmpty {
                model.probes.checkAll(model.servers.filter { $0.subscription == nil })
                return
            }
            let groups = subscriptionRows()
            guard let source = groups.keys.first(where: { identifier($0) == id }) else {
                throw ProxyError("Подписка уже удалена")
            }
            if type == "refreshGroup" {
                try await model.importSubscription(source)
            } else {
                let ids = Set((groups[source] ?? []).compactMap { $0["id"] })
                model.probes.checkAll(model.servers.filter { ids.contains($0.id) })
            }
        case "startFinder":
            finder.load()
            guard finder.options.hasActiveSources else {
                throw ProxyError(finder.message.isEmpty ? "Добавьте источник в параметрах поиска" : finder.message)
            }
            finder.start()
            if !finder.running, !finder.message.isEmpty { throw ProxyError(finder.message) }
        case "stopFinder": finder.stop()
        case "checkProfiles": model.checkCatalogUpdates()
        case "refreshProfiles": await model.applyCatalogUpdate()
        case "check":
            model.probes.checkAll(model.servers)
        default:
            guard !model.busy else { throw ProxyError("Дождитесь завершения операции") }
            switch type {
            case "addFound":
                let id = try string("id")
                guard let server = finder.report.servers.first(where: { identifier($0.uri) == id }) else {
                    throw ProxyError("Результаты поиска изменились")
                }
                try await model.saveServer(id: nil, name: server.name, link: server.uri)
            case "setPort":
                guard let port = action["port"] as? UInt16 else { throw ProxyError("Введите номер порта") }
                try ProxyService.validatePort(port)
                await model.setPort(port)
                if model.state.port != port { throw ProxyError(model.state.error ?? "Не удалось изменить порт") }
            case "setAutostart":
                guard let enabled = action["enabled"] as? Bool else { throw ProxyError("Некорректный параметр автозапуска") }
                try await AppLogin.setEnabled(enabled)
            case "clearYoutubeStatistics": try await model.youtube(.clearStatistics)
            case "clearYoutubeHistory": try await model.youtube(.clearHistory)
            case "restoreYoutube": try await model.youtube(.restore(string("host")))
            case "toggle": model.isConnected.toggle()
            case "importProfile":
                let document = try EditableProfileConfiguration.parse(string("json"))
                try await model.importConfiguration(document, replacing: action["id"] as? String)
            case "selectServer": model.choose(try server())
            case "saveProfile":
                let id = try string("id")
                guard !id.hasPrefix("recommended:"),
                      let original = id.isEmpty ? draft : model.personalConfigurations.first(where: { $0.key == id }) else {
                    throw ProxyError("Свой профиль не найден")
                }
                let changed = try EditableProfileConfiguration.parse(string("json")).updating(original)
                await model.saveConfiguration(changed)
                if let error = model.state.error { throw ProxyError(error) }
                if id.isEmpty { draft = nil }
            case "renameProfile", "removeProfile":
                let id = try string("id")
                guard !id.hasPrefix("recommended:"), model.personalConfigurations.contains(where: { $0.key == id })
                    else { throw ProxyError("Свой профиль не найден") }
                if type == "renameProfile" {
                    await model.renameConfiguration(id, to: try string("name"))
                } else {
                    await model.removeConfiguration(id)
                }
                if let error = model.state.error { throw ProxyError(error) }
            case "copyProfile":
                let id = try string("id")
                if let entry = model.catalog.profiles.first(where: { $0.key == id }) {
                    model.useRecommended(entry, copying: true)
                } else if await model.createConfiguration(copying: id) == nil {
                    throw ProxyError(model.state.error ?? "Не удалось создать копию профиля")
                }
            case "configureProfile":
                guard let object = action["routes"] as? [String: Any] else { throw ProxyError("Нет настроек маршрутизации") }
                try await model.configureProfile(JSONDecoder().decode(ProfileRoutes.self, from: JSONSerialization.data(withJSONObject: object)), wireguard: action["removeProton"] as? Bool == true ? "" : nil,
                    proton: try action["proton"].map { try JSONSerialization.data(withJSONObject: $0) })
            case "selectProfile":
                let id = try string("id")
                if let profile = model.catalog.profiles.first(where: { $0.key == id }) { model.useRecommended(profile) }
                else if model.state.configurations.contains(where: { $0.key == id }) { model.selectConfiguration(id) }
                else { throw ProxyError("Профиль уже удалён") }
            case "setAuto":
                guard let enabled = action["enabled"] as? Bool else { throw ProxyError("Некорректный параметр автопереключения") }
                if enabled && model.servers.count < 2 { throw ProxyError("Для автопереключения нужны хотя бы два сервера") }
                try await model.setAutoSwitch(enabled)
            case "reorderServers":
                let group = try string("groupId")
                let source = subscriptionRows().keys.first { identifier($0) == group }
                guard group.isEmpty || source != nil, let ids = action["ids"] as? [String] else {
                    throw ProxyError("Список серверов изменился")
                }
                try await model.reorderServers(ids, source: source)
            case "reorderProfiles":
                guard let ids = action["ids"] as? [String] else { throw ProxyError("Некорректный список профилей") }
                await model.reorderConfigurations(ids)
                if let error = model.state.error { throw ProxyError(error) }
            case "setPriority":
                guard let ids = action["ids"] as? [String] else { throw ProxyError("Некорректный порядок серверов") }
                try await model.setPriority(ids)
            case "editServer":
                try await model.saveServer(id: try server().id, name: string("name"), link: string("value"))
            case "addServer":
                let value = try string("value").trimmingCharacters(in: .whitespacesAndNewlines)
                if value.lowercased().hasPrefix("http://") || value.lowercased().hasPrefix("https://") {
                    try await model.importSubscription(value)
                } else {
                    try await model.saveServer(id: nil, name: action["name"] as? String ?? "", link: value)
                }
            case "removeServer":
                let item = try server()
                var source = item.subscription
                if let group = action["groupId"] as? String {
                    let sources = [item.subscription].compactMap { $0 } + Array((item.otherSubscriptionNames ?? [:]).keys)
                    guard let chosen = sources.first(where: { identifier($0) == group }) else {
                        throw ProxyError("Состав подписки изменился")
                    }
                    source = chosen
                }
                try await model.removeServer(item.id, source: source)
            default: throw ProxyError("Неизвестное действие")
            }
        }
    }
}

@MainActor
enum AppLogin {
    static func setEnabled(_ enabled: Bool) async throws {
        let service = SMAppService.mainApp
        let registered = service.status == .enabled || service.status == .requiresApproval
        if enabled && !registered {
            try service.register()
        } else if !enabled && registered {
            try await service.unregister()
        }
        if enabled && service.status == .requiresApproval {
            SMAppService.openSystemSettingsLoginItems()
        }
    }
}
