import Foundation
import ServiceManagement
import AppKit
import Darwin
import Combine
import OSLog

struct StrategySelection: Codable, Equatable, Sendable {
    var strategy = "general-exp"
    var ipset = "cloudflare"
    var custom: CustomPolicyConfiguration?
    var networkProfiles: [NetworkRuleProfile]?

    var usesVless: Bool { custom?.usesExit("vless") ?? true }
}

struct ProxySettings: Codable, Sendable {
    var port: UInt16 = 49956
    var defaultConfiguration: ProfileConfiguration? // Legacy Wi-Fi storage, removed during migration.
    var selectedProfileID: String?
    var configurations: [ProfileConfiguration]?
    var warpAccepted: Bool?
    var wireguard: String?
    var lastEnabled = false
    var fastRetry: Bool?
    var selection: StrategySelection?

    mutating func migrateMergedRecommendation() -> Bool {
        let retired = "recommended:githubassets-vless"
        let replacement = "recommended:youtube-3ggl-direct"
        guard let snapshot = configurations?.first(where: { $0.key == retired }) else { return false }
        configurations?.removeAll { $0.key == retired }
        if selectedProfileID == retired {
            // Keep the installed rules until the normal catalog update validates and applies them.
            configurations?.removeAll { $0.key == replacement }
            configurations?.append(snapshot.copied(to: replacement, name: snapshot.name))
            selectedProfileID = replacement
        }
        return true
    }
}

struct ProxyState: Sendable {
    var proton: [String:String]?
    var hasWireGuard: Bool { proton != nil }
    var priorityIndex: Int?
    var youtubeStatus: YouTubeStatus?
    var youtubeExclusions: [String:Int] = [:]
    var port: UInt16 = 49956
    var running = false
    var enabled = false
    var fastRetry = false
    var error: String?
    var selection = StrategySelection()
    var configurations: [ProfileConfiguration] = []
    var selectedProfileID: String?
    var activeConfiguration: ProfileConfiguration?
}

enum YouTubeAction: Sendable {
    case restore(String)
    case clearHistory
    case clearStatistics
}

actor ProxyService {
    private func protonRequest(_ selection: Data? = nil) throws -> [String:Any] {
        var request: [String:Any] = [:]
        if let source = settings.wireguard { request["previous"] = source }
        if let selection { request["selection"] = try JSONSerialization.jsonObject(with: selection) }
        let bytes = try JSONSerialization.data(withJSONObject: request)
        guard let reply = bytes.withUnsafeBytes({ v2dpi_proton($0.bindMemory(to: UInt8.self).baseAddress, $0.count) })
            else { throw ProxyError("Ошибка чтения настроек Proton VPN") }
        defer { v2dpi_free_string(reply) }
        let object = try JSONSerialization.jsonObject(with: Data(String(cString: reply).utf8)) as? [String:Any] ?? [:]
        if let error = object["error"] as? String { throw ProxyError(error) }
        return object
    }

    private var protonInfo: [String:String]? {
        guard settings.wireguard != nil, let info = try? protonRequest() else { return nil }
        return info.compactMapValues { $0 as? String }
    }

    func protonProbe(_ payload: Data) async throws -> Data {
        guard let request = try JSONSerialization.jsonObject(with: payload) as? [String:Any],
              let hop = request["hop"] as? String else { throw ProxyError("Выберите маршрут") }
        var input: [String:Any] = ["hop":hop]
        input["selection"] = request["selection"]
        input["previous"] = settings.wireguard
        input["active"] = activeConfiguration?.routes?.wireguardVia
        let data = try JSONSerialization.data(withJSONObject: input)
        return try await Task.detached(priority: .utility) {
            let process = Process(), pipe = Pipe(), output = Pipe()
            process.executableURL = Bundle.main.executableURL?.deletingLastPathComponent().appendingPathComponent("v2dpi-agent")
            process.arguments = ["__proton"]
            process.standardInput = pipe
            process.standardOutput = output
            process.standardError = FileHandle.nullDevice
            try process.run()
            defer { if process.isRunning { _ = ProcessShutdown.stop(process) } }
            try pipe.fileHandleForWriting.write(contentsOf: data)
            try pipe.fileHandleForWriting.close()
            let deadline = ContinuousClock.now.advanced(by: .seconds(25))
            while process.isRunning {
                guard ContinuousClock.now < deadline else { throw ProxyError("Время проверки истекло") }
                try await Task.sleep(for: .milliseconds(50))
            }
            return output.fileHandleForReading.readDataToEndOfFile()
        }.value
    }

    func protonCredential(_ selection: Data) throws -> String {
        guard let credential = try protonRequest(selection)["credential"] as? String
            else { throw ProxyError("Выберите файл .conf из Proton VPN") }
        return credential
    }

    private let checkTunnel: () throws -> Void
    private let profile: () throws -> Data
    private let clientFactory: () throws -> HelperClient
    private let installHelper: () throws -> Void
    private let logger = Logger(subsystem: "com.jellybebra.zapret-cudy", category: "lifecycle")
    private var recoveryPending = false
    private var migrateSettings = false
    private var freshInstall = false
    private var settingsLoadError: String?
    func prepareInitialProfile(_ catalog: RecommendedCatalog) -> ProxyState {
        guard freshInstall, settings.selectedProfileID == nil, (settings.configurations ?? []).isEmpty,
              let entry = catalog.profiles.first else { return state() }
        do {
            let blank = ProfileConfiguration(key: entry.key, name: entry.document.name, fastRetry: false,
                selection: StrategySelection(), policy: PolicySnapshot(strategy: "", entries: []))
            var config = try entry.document.updating(blank)
            config.routes = entry.routes
            settings.configurations = [config]
            settings.selectedProfileID = config.key
            freshInstall = false
            try save()
        } catch { self.error = error.localizedDescription }
        return state()
    }
    private var settings = ProxySettings()
    private var client: HelperClient?
    private var activeConfiguration: ProfileConfiguration?
    private(set) var liveTrial: LiveTrial?
    private var trialTimer: Task<Void, Never>?
    private var priorityIndex: Int?
    private var youtubeStatus: YouTubeStatus?
    private var youtubeExclusions: [String:Int] = [:]
    private var running = false
    private var error: String?
    private var reconnectAfter = Date.distantPast
    let settingsURL: URL

    init(settingsURL: URL? = nil, profile: @escaping () throws -> Data = VLESSProfile.load,
         checkTunnel: @escaping () throws -> Void = ProxyService.checkTunnelConflict,
         installHelper: @escaping () throws -> Void = HelperInstaller.install,
         clientFactory: @escaping () throws -> HelperClient = { try HelperClient() }) {
        self.profile = profile
        self.checkTunnel = checkTunnel
        self.clientFactory = clientFactory
        self.installHelper = installHelper
        self.settingsURL = settingsURL ?? FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("com.jellybebra.zapret-cudy", isDirectory: true)
            .appendingPathComponent("settings.json")
        do {
            var data = try Data(contentsOf: self.settingsURL)
            guard var raw = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                throw ProxyError("Некорректный формат настроек")
            }
            // Repair only the port, including numbers outside UInt16, before decoding profiles.
            if !Self.isValidPort(raw["port"] as? UInt16 ?? 0) {
                raw["port"] = settings.port
                data = try JSONSerialization.data(withJSONObject: raw)
                self.error = "Недопустимый порт в настройках. Используется порт \(settings.port)"
            }
            settings = try JSONDecoder().decode(ProxySettings.self, from: data)
            var migratedProton = false
            // Preserve the saved policy snapshot. The engine treats the old exit tag as WARP.
            for index in settings.configurations?.indices ?? 0..<0 where settings.configurations?[index].routes?.wireguardVia == "vless" {
                settings.configurations?[index].routes?.wireguardVia = "warp"
                migratedProton = true
            }
            let configs = (raw["configurations"] as? [[String: Any]] ?? []) + [raw["defaultConfiguration"] as? [String: Any]].compactMap { $0 }
            migrateSettings = settings.migrateMergedRecommendation() || migratedProton || configs.contains { $0["savedAt"] != nil || $0["server"] != nil || $0["port"] != nil }
        } catch CocoaError.fileReadNoSuchFile {
            freshInstall = true
        } catch {
            settingsLoadError = "Не удалось прочитать настройки. Восстановите settings.json и перезапустите V2DPI"
            self.error = settingsLoadError
        }
    }

    static func checkTunnelConflict() throws {
        let probe = Process()
        guard let exe = Bundle.main.executableURL?.deletingLastPathComponent().appendingPathComponent("zapret-helper") else {
            throw ProxyError("Не найден сетевой помощник")
        }
        probe.executableURL = exe
        probe.arguments = ["--check-tun"]
        probe.standardOutput = FileHandle.nullDevice
        probe.standardError = FileHandle.nullDevice
        try probe.run()
        probe.waitUntilExit()
        guard probe.terminationStatus == 0 else {
            throw ProxyError("Системный маршрут уже занят другим TUN либо недоступен")
        }
    }

    private static func isValidPort(_ port: UInt16) -> Bool {
        port >= 1024 && !(41000...42023).contains(port)
    }

    static func validatePort(_ port: UInt16) throws {
        guard isValidPort(port) else {
            throw ProxyError("Порт: 1024–65535, кроме служебных 41000–42023")
        }
    }

    private func checkPort(_ port: UInt16) throws {
        try Self.validatePort(port)
        let fd = socket(AF_INET, SOCK_STREAM, 0)
        guard fd >= 0 else { throw ProxyError("Не удалось проверить порт") }
        defer { Darwin.close(fd) }
        var address = sockaddr_in()
        address.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        address.sin_family = sa_family_t(AF_INET)
        address.sin_port = port.bigEndian
        address.sin_addr.s_addr = inet_addr("127.0.0.1")
        let result = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
        // A user-owned bind can fail on TIME_WAIT sockets from the broker's UID
        // after a clean restart. Detect listeners here; the helper owns the final bind.
        guard result != 0 else { throw ProxyError("Порт \(port) уже занят. Выберите другой") }
        guard errno == ECONNREFUSED else { throw ProxyError("Не удалось проверить порт \(port)") }
    }

    private func save() throws {
        if let settingsLoadError { throw ProxyError(settingsLoadError) }
        try FileManager.default.createDirectory(at: settingsURL.deletingLastPathComponent(), withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        let data = try JSONEncoder().encode(settings)
        try data.write(to: settingsURL, options: .atomic)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: settingsURL.path)
    }

    private func connect(allowInstall: Bool, upgradeOutdated: Bool = false) throws {
        if client != nil { return }
        // An authenticated error status describes the previous worker failure;
        // it does not mean the helper needs reinstalling.
        do {
            let connection = try clientFactory()
            _ = try connection.request("status")
            client = connection
            return
        } catch is OutdatedHelper {
            guard allowInstall || upgradeOutdated else { throw OutdatedHelper() }
        } catch {
            guard allowInstall else { throw error }
        }
        try installHelper()
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        while ContinuousClock.now < deadline {
            if let connection = try? clientFactory(), (try? connection.request("status")) != nil {
                client = connection
                return
            }
            Thread.sleep(forTimeInterval: 0.2)
        }
        throw ProxyError("Помощник не запустился после установки")
    }

    @MainActor private static func confirmWarp() -> Bool {
        let prompt = NSAlert()
        prompt.messageText = "Подключить Cloudflare WARP?"
        prompt.informativeText = "V2DPI зарегистрирует устройство в Cloudflare. Подключаясь, вы принимаете условия WARP."
        prompt.addButton(withTitle: "Подключить")
        prompt.addButton(withTitle: "Отмена")
        prompt.addButton(withTitle: "Открыть условия")
        NSApp.activate(ignoringOtherApps: true)
        while true {
            switch prompt.runModal() {
            case .alertFirstButtonReturn: return true
            case .alertThirdButtonReturn: NSWorkspace.shared.open(URL(string: "https://www.cloudflare.com/application/terms/")!)
            default: return false
            }
        }
    }

    private func start(allowInstall: Bool, upgradeOutdated: Bool = false, nodeOverride: Data? = nil,
                       automatic: Bool = false, preview: ProfileConfiguration? = nil) throws {
        if running { return }
        try connect(allowInstall: allowInstall, upgradeOutdated: upgradeOutdated)
        let configuration = preview ?? selectedConfiguration
        let selection = configuration?.selection ?? self.selection
        if let config = configuration {
            let policy = try inspectPolicy(selection: config.selection, networkKey: nil)
            if config.needsInitialValidation {
                // Capture and validate the bundled rules on the first explicit connection.
                let reply = try client!.request("validate", port: settings.port, selection: config.selection)
                guard reply.ok else { throw ProxyError(reply.error ?? "Ошибка проверки профиля") }
                if let index = settings.configurations?.firstIndex(where: { $0.key == config.key }) {
                    settings.configurations?[index].policy = policy
                    try save()
                }
            } else if !policy.matchesSaved(config.policy) {
                throw ProxyError("Движок изменился: профиль «\(config.displayName)» требует проверки и повторного сохранения")
            }
        }
        if configuration?.selection.custom?.usesExit("warp") == true && settings.warpAccepted != true {
            let agreed = Thread.isMainThread ? MainActor.assumeIsolated { Self.confirmWarp() } : DispatchQueue.main.sync { Self.confirmWarp() }
            guard agreed else { throw ProxyError("Регистрация WARP отменена") }
            settings.warpAccepted = true
            try save()
        }
        let port = settings.port
        let connection = selection.usesVless ? try (nodeOverride ?? profile()) : Data(#"{"serverless":true}"#.utf8)
        let node = try VLESSProfile.connectionProfile(connection, fastRetry: configuration?.fastRetry ?? settings.fastRetry ?? false)
        var session = selection
        if configuration?.key.hasPrefix("recommended:") == true,
           (try JSONSerialization.jsonObject(with: node) as? [String: Any])?["serverless"] as? Bool == true {
            try session.custom?.applyServerlessBuiltIn()
        }
        try checkTunnel()
        try checkPort(port)
        let wireguard = selection.custom?.usesExit("wireguard") == true ? settings.wireguard : nil
        let reply = try client!.request("start", port: port, selection: session, node: node, wireguard: wireguard)
        activeConfiguration = configuration
        priorityIndex = reply.priorityIndex
        youtubeStatus = reply.youtubeStatus
        youtubeExclusions = reply.youtubeExclusions ?? [:]
        running = reply.running
        logger.notice("Proxy start replied: ok=\(reply.ok), running=\(reply.running)")
        guard reply.ok, reply.running, reply.port == port else {
            // A transient failure during recovery is not a request to disconnect.
            if !automatic {
                settings.lastEnabled = false
                recoveryPending = false
                try save()
            }
            throw ProxyError(reply.error ?? "Не удалось запустить маршрутизацию")
        }
        reconnectAfter = .distantPast
    }

    private func stop() throws {
        logger.notice("Stopping network session")
        if let client {
            let reply: HelperReply
            do { reply = try client.request("stop") }
            catch {
                client.disconnect()
                self.client = nil
                running = false
                throw error
            }
            running = reply.running
            logger.notice("Proxy stop replied: ok=\(reply.ok), running=\(reply.running)")
            guard reply.ok, !reply.running else { throw ProxyError(reply.error ?? "Не удалось остановить прокси") }
        }
        running = false
        finishTrial()
    }

    private var selectedConfiguration: ProfileConfiguration? {
        settings.configurations?.first { $0.key == settings.selectedProfileID }
    }

    private var selection: StrategySelection {
        selectedConfiguration?.selection ?? settings.selection ?? StrategySelection()
    }

    private func liveNetwork() throws -> String {
        guard running, settings.lastEnabled, !recoveryPending, let client,
              let reply = try? client.request("network", timeout: 3), reply.ok, reply.running,
              let key = reply.networkKey else { throw ProxyError("Нет активного подключения V2DPI") }
        return key
    }

    func liveExport() throws -> LiveDraft {
        guard liveTrial == nil, let saved = selectedConfiguration, saved.selection == activeConfiguration?.selection else {
            throw ProxyError("Для экспорта нужен активный сохранённый профиль")
        }
        return try LiveDraft(saved, networkKey: liveNetwork())
    }

    func beginTrial(_ draft: LiveDraft, seconds: Int) throws {
        guard (5...300).contains(seconds), liveTrial == nil, let saved = selectedConfiguration,
              saved.selection == activeConfiguration?.selection, let client else {
            throw ProxyError("Нужен активный профиль без пробы и срок от 5 до 300 секунд")
        }
        let network = try liveNetwork()
        var candidate = try draft.candidate(for: saved, networkKey: network)
        candidate.policy = try inspectPolicy(selection: candidate.selection, networkKey: nil)
        let validation = try client.request("validate", port: settings.port, selection: candidate.selection)
        guard validation.ok else { throw ProxyError(validation.error ?? "Ошибка проверки правил") }
        guard try liveNetwork() == network else { throw ProxyError("Сеть изменилась во время проверки") }
        // Keep settings and the saved policy untouched, including on a failed start.
        try stop()
        do {
            try start(allowInstall: false, automatic: true, preview: candidate)
            guard try liveNetwork() == network else { throw ProxyError("Сеть изменилась при запуске") }
        } catch {
            let failure = error.localizedDescription
            do {
                try stop()
                try start(allowInstall: false, automatic: true)
            } catch {
                let message = failure + ". Восстановление: " + error.localizedDescription
                self.error = message
                throw ProxyError(message)
            }
            throw ProxyError("Проба не запустилась. Восстановлен прежний профиль. " + failure)
        }
        error = nil
        let trial = LiveTrial(deadline: .now.advanced(by: .seconds(seconds)), networkKey: network)
        liveTrial = trial
        trialTimer = Task { [weak self] in
            do { try await Task.sleep(until: trial.deadline, tolerance: .milliseconds(50), clock: .continuous) }
            catch { return }
            await self?.expireTrial(trial.id)
        }
    }

    private func finishTrial() {
        trialTimer?.cancel()
        trialTimer = nil
        liveTrial = nil
    }

    private func expireTrial(_ id: UUID) {
        guard liveTrial?.id == id else { return }
        do { try rollbackTrial(id) }
        catch { self.error = error.localizedDescription }
    }

    func rollbackTrial(_ id: UUID) throws {
        guard liveTrial?.id == id else { throw ProxyError("Эта проба уже завершена") }
        try stop()
        if settings.lastEnabled { try start(allowInstall: false, automatic: true) }
        error = nil
    }

    func liveCaches() throws -> LiveCaches {
        guard running, let client else { throw ProxyError("Нет подключения V2DPI") }
        let reply = try client.request("status", timeout: 3)
        guard reply.ok, reply.running, let status = reply.youtubeStatus else {
            throw ProxyError("Статистика YouTube недоступна для текущего подключения")
        }
        return LiveCaches(session: status.session, exclusions: reply.youtubeExclusions ?? [:],
                          stats: status.stats ?? [:], events: status.events)
    }

    func youtube(_ action: YouTubeAction) throws -> ProxyState {
        guard running, let client else { throw ProxyError("Подключение завершено") }
        let reply: HelperReply
        switch action {
        case .restore(let host): reply = try client.request("restoreYoutube", timeout: 3, host: host)
        case .clearHistory: reply = try client.request("clearYoutubeHistory", timeout: 3)
        case .clearStatistics: reply = try client.request("clearYoutubeStatistics", timeout: 3)
        }
        guard reply.ok else { throw ProxyError(reply.error ?? "Кэши YouTube недоступны для этого подключения") }
        youtubeStatus = reply.youtubeStatus
        youtubeExclusions = reply.youtubeExclusions ?? [:]
        return state()
    }

    func state() -> ProxyState {
        return ProxyState(proton: protonInfo, priorityIndex: running ? priorityIndex : nil, youtubeStatus: running ? youtubeStatus : nil, youtubeExclusions: running ? youtubeExclusions : [:], port: settings.port, running: running, enabled: settings.lastEnabled, fastRetry: selectedConfiguration?.fastRetry ?? settings.fastRetry ?? false, error: error, selection: selection, configurations: settings.configurations ?? [], selectedProfileID: settings.selectedProfileID, activeConfiguration: activeConfiguration)
    }

    func choose(_ candidate: ProxyServer) -> ProxyState {
        error = nil
        do {
            if settings.lastEnabled && selection.usesVless {
                let previous = try profile()
                try VLESSProfile.probe(candidate, fastRetry: activeConfiguration?.fastRetry ?? settings.fastRetry ?? false)
                try stop()
                do {
                    try start(allowInstall: false, nodeOverride: candidate.outbound)
                    try VLESSProfile.select(candidate)
                } catch {
                    let failure = error.localizedDescription
                    try stop()
                    settings.lastEnabled = true
                    try save()
                    try start(allowInstall: false, nodeOverride: previous)
                    throw ProxyError("Смена сервера не удалась. Восстановлен предыдущий сервер. " + failure)
                }
            } else {
                try VLESSProfile.select(candidate)
            }
        } catch { self.error = error.localizedDescription }
        return state()
    }

    func changeServers(_ mutate: @Sendable (inout ServerLibrary) throws -> Void, store: ServerStore = .shared) -> ProxyState {
        error = nil
        var restarting = false
        do {
            let previous = try store.read()
            var next = previous
            try mutate(&next)
            guard next != previous else { return state() }
            if next.cascade?.enabled == true { _ = try next.connectionData() }
            if settings.lastEnabled && selection.usesVless && previous.routeOutbounds != next.routeOutbounds {
                let data = try next.connectionData()
                restarting = true
                try stop()
                try start(allowInstall: false, nodeOverride: data)
            }
            try store.change { current in
                guard current == previous else { throw ProxyError("Список серверов изменился. Повторите действие") }
                current = next
            }
        } catch {
            let reason = error.localizedDescription
            if restarting {
                do { try stop(); settings.lastEnabled = true; try save(); try start(allowInstall: false) }
                catch { self.error = reason + ". Восстановление: " + error.localizedDescription; return state() }
            }
            self.error = reason
        }
        return state()
    }

    func setPort(_ port: UInt16) -> ProxyState {
        guard port != settings.port else { return state() }
        let previous = settings.port
        let wasEnabled = settings.lastEnabled
        var stopped = false
        error = nil
        do {
            try checkPort(port)
            if running { stopped = true; try stop() }
            settings.port = port
            if wasEnabled { try start(allowInstall: false) }
            try save()
        } catch {
            let failure = error.localizedDescription
            settings.port = previous
            if stopped {
                do { try stop(); settings.lastEnabled = wasEnabled; try save(); if wasEnabled { try start(allowInstall: false) } }
                catch { self.error = failure + ". Восстановление: " + error.localizedDescription; return state() }
            }
            self.error = failure
        }
        return state()
    }

    func setFastRetry(_ enabled: Bool) -> ProxyState {
        if liveTrial != nil, var saved = selectedConfiguration { saved.fastRetry = enabled; return saveConfiguration(saved) }
        if var config = activeConfiguration { config.fastRetry = enabled; return saveConfiguration(config) }
        guard enabled != (settings.fastRetry ?? false) else { return state() }
        let previous = settings.fastRetry
        let wasEnabled = settings.lastEnabled
        error = nil
        do {
            settings.fastRetry = enabled
            try save()
            if wasEnabled {
                try stop()
                try start(allowInstall: false)
            }
        } catch {
            let failure = error.localizedDescription
            settings.fastRetry = previous
            settings.lastEnabled = wasEnabled
            do {
                try save()
                if wasEnabled {
                    try stop()
                    try start(allowInstall: false)
                }
                self.error = "Настройка не применена. " + failure
            } catch {
                settings.lastEnabled = false
                try? save()
                self.error = "Не удалось восстановить подключение. " + error.localizedDescription
            }
        }
        return state()
    }

    func resume() -> ProxyState {
        do { try migrateWiFiConfigurations() }
        catch { self.error = "Не удалось перенести профили: " + error.localizedDescription; return state() }
        if migrateSettings {
            do { try save(); migrateSettings = false }
            catch { self.error = "Не удалось обновить настройки: " + error.localizedDescription; return state() }
        }
        if settings.lastEnabled {
            // Older releases also preserve lastEnabled, but pass no relaunch flag.
            do { try start(allowInstall: false, upgradeOutdated: true, automatic: true) }
            catch { self.error = error.localizedDescription }
        }
        return state()
    }

    func setEnabled(_ enabled: Bool) -> ProxyState {
        error = nil
        if enabled && selectedConfiguration == nil {
            error = settingsLoadError ?? "Выберите профиль"
            return state()
        }
        do {
            // Record user intent before cleanup: a failed stop must never re-enable us.
            settings.lastEnabled = enabled
            recoveryPending = false
            try save()
            logger.notice("User requested enabled=\(enabled)")
            if enabled { try start(allowInstall: true) } else { try stop() }
        } catch {
            self.error = error.localizedDescription
            if enabled {
                try? stop()
                settings.lastEnabled = false
                try? save()
            }
        }
        return state()
    }

    func currentNetwork() throws -> HelperReply {
        try connect(allowInstall: false)
        let reply = try client!.request("network")
        guard reply.ok, reply.networkKey != nil else { throw ProxyError(reply.error ?? "Не удалось определить сеть") }
        return reply
    }

    func inspectPolicy(selection: StrategySelection, networkKey: String?) throws -> PolicySnapshot {
        try connect(allowInstall: false)
        let reply = try client!.request("policy", selection: selection, timeout: 10, networkKey: networkKey)
        guard reply.ok, let policy = reply.policy else { throw ProxyError(reply.error ?? "Не удалось прочитать правила") }
        return policy
    }

    func setNetworkProfiles(_ profiles: [NetworkRuleProfile]) -> ProxyState {
        let previous = settings
        error = nil
        var selection = settings.selection ?? StrategySelection()
        selection.networkProfiles = profiles
        do { try NetworkRuleProfile.validate(selection) }
        catch { self.error = error.localizedDescription; return state() }
        do {
            if settings.lastEnabled { try stop() }
            settings.selection = selection
            if previous.lastEnabled { try start(allowInstall: false) }
            try save()
        } catch {
            let failure = error.localizedDescription
            try? stop()
            settings = previous
            do {
                try save()
                if previous.lastEnabled { try start(allowInstall: false) }
                self.error = "Правила не применены. Восстановлены прежние настройки. " + failure
            } catch { self.error = failure + ". Восстановление: " + error.localizedDescription }
        }
        return state()
    }

    private func migrateWiFiConfigurations() throws {
        guard settings.selectedProfileID == nil,
              settings.defaultConfiguration != nil || (settings.configurations ?? []).contains(where: { $0.key.count == 64 && $0.key.allSatisfy(\.isHexDigit) }) else { return }
        let before = settings
        do {
            try connect(allowInstall: false, upgradeOutdated: settings.lastEnabled)
            // Only migration consults the former binding, to retain the currently used profile.
            let previousKey = (try? client!.request("network"))?.networkKey
            var old = settings.configurations ?? []
            let preferredKey = old.contains(where: { $0.key == previousKey }) ? previousKey : settings.defaultConfiguration?.key
            if let base = settings.defaultConfiguration { old.append(base) }
            var converted: [ProfileConfiguration] = []
            var selectedID: String?
            for previous in old {
                var config = try EditableProfileConfiguration(previous).updating(previous)
                config.key = UUID().uuidString
                config.name = ProfileConfiguration.availableName(previous.name, among: converted.map(\.name))
                config.policy = try inspectPolicy(selection: config.selection, networkKey: nil)
                if previous.key == preferredKey { selectedID = config.key }
                converted.append(config)
            }
            settings.configurations = converted
            settings.selectedProfileID = selectedID ?? converted.first?.key
            settings.defaultConfiguration = nil
            settings.selection = nil; settings.fastRetry = nil
            try save()
            migrateSettings = false
        } catch { settings = before; throw error }
    }

    func newConfiguration() -> (ProxyState, ProfileConfiguration?) {
        error = nil
        do {
            try connect(allowInstall: true)
            var selection = settings.selection ?? StrategySelection(); selection.networkProfiles = nil
            let policy = try inspectPolicy(selection: selection, networkKey: nil)
            let initial = ProfileConfiguration(key: UUID().uuidString,
                name: ProfileConfiguration.availableName("Новый профиль", among: (settings.configurations ?? []).map(\.name)),
                fastRetry: false, selection: selection, policy: policy)
            let config = try EditableProfileConfiguration(initial).updating(initial)
            return (state(), config)
        } catch { self.error = error.localizedDescription; return (state(), nil) }
    }

    func createConfiguration(copying key: String) -> ProxyState {
        error = nil
        guard let original = settings.configurations?.first(where: { $0.key == key }) else {
            error = "Профиль не найден"; return state()
        }
        let config = original.copied(to: UUID().uuidString, name: ProfileConfiguration.copyName(original.name, among: (settings.configurations ?? []).map(\.name)))
        return storeConfiguration(config, refreshPolicy: false)
    }

    func applySelectedRecommendation(from catalog: RecommendedCatalog) -> ProxyState {
        guard let entry = catalog.update(for: selectedConfiguration) else { return state() }
        return useRecommended(entry, copying: false)
    }

    func useRecommended(_ entry: RecommendedProfile, copying: Bool, wireguard: String? = nil) -> ProxyState {
        do {
            let key = copying ? UUID().uuidString : entry.key
            let document = copying && selectedConfiguration?.key == entry.key
                ? try selectedConfiguration.map(EditableProfileConfiguration.init) ?? entry.document
                : entry.document
            var config = try configuration(from: document, key: key)
            if copying {
                config.name = ProfileConfiguration.copyName(config.name, among: (settings.configurations ?? []).map(\.name))
            }
            if !copying && entry.id == "configured" { config.routes = entry.routes }
            return storeConfiguration(config, refreshPolicy: true, select: !copying, wireguard: wireguard)
        } catch { self.error = error.localizedDescription; return state() }
    }

    private func configuration(from document: EditableProfileConfiguration, key: String) throws -> ProfileConfiguration {
        let blank = ProfileConfiguration(key: key, name: document.name, fastRetry: false,
            selection: StrategySelection(), policy: PolicySnapshot(strategy: "", entries: []))
        let config = try document.updating(blank)
        try connect(allowInstall: true)
        return config
    }

    func importConfiguration(_ document: EditableProfileConfiguration, replacing key: String? = nil) -> ProxyState {
        do {
            if let key {
                guard !key.hasPrefix("recommended:"), let original = settings.configurations?.first(where: { $0.key == key }) else {
                    throw ProxyError("Свой профиль не найден")
                }
                var replacement = document
                replacement.name = original.name
                let updated = try replacement.updating(original)
                try connect(allowInstall: true)
                return storeConfiguration(updated, refreshPolicy: true)
            }
            return try storeConfiguration(configuration(from: document, key: UUID().uuidString), refreshPolicy: true)
        } catch { self.error = error.localizedDescription; return state() }
    }

    func selectConfiguration(_ key: String) -> ProxyState {
        guard key != settings.selectedProfileID else { return state() }
        let before = settings
        var activationAttempted = false
        error = nil
        do {
            guard let config = settings.configurations?.first(where: { $0.key == key }) else { throw ProxyError("Профиль не найден") }
            if before.lastEnabled {
                let policy = try inspectPolicy(selection: config.selection, networkKey: nil)
                if config.needsInitialValidation {
                    if let index = settings.configurations?.firstIndex(where: { $0.key == key }) { settings.configurations?[index].policy = policy }
                } else if !policy.matchesSaved(config.policy) { throw ProxyError("Профиль требует проверки после обновления движка") }
            }
            settings.selectedProfileID = key
            if before.lastEnabled { activationAttempted = true; try stop(); try start(allowInstall: false) }
            try save()
        } catch {
            let failure = error.localizedDescription
            settings = before
            if activationAttempted {
                do { try stop(); try save(); if before.lastEnabled { try start(allowInstall: false) } }
                catch { self.error = failure + ". Восстановление: " + error.localizedDescription; return state() }
            }
            self.error = "Профиль не переключён: " + failure
        }
        return state()
    }

    func reorderConfigurations(_ ids: [String], catalogKeys: Set<String>) -> ProxyState {
        let old = settings.configurations
        error = nil
        do {
            settings.configurations = try reorderedSubset(old ?? [], ids: ids) {
                !$0.key.hasPrefix("recommended:") && !catalogKeys.contains($0.key)
            }
            try save()
        } catch {
            settings.configurations = old
            self.error = error.localizedDescription
        }
        return state()
    }

    func renameConfiguration(_ key: String, to name: String) -> ProxyState {
        guard var profile = settings.configurations?.first(where: { $0.key == key }) else {
            error = "Профиль не найден"
            return state()
        }
        profile.name = name
        return storeConfiguration(profile, refreshPolicy: false)
    }

    func removeConfiguration(_ key: String) -> ProxyState {
        error = nil
        let before = settings
        do {
            guard key != settings.selectedProfileID else { throw ProxyError("Сначала выберите другой профиль") }
            settings.configurations?.removeAll { $0.key == key }
            try save()
        } catch { settings = before; self.error = error.localizedDescription }
        return state()
    }

    func saveConfiguration(_ configuration: ProfileConfiguration) -> ProxyState {
        storeConfiguration(configuration, refreshPolicy: true)
    }

    private func storeConfiguration(_ configuration: ProfileConfiguration, refreshPolicy: Bool, select: Bool = false, wireguard: String? = nil) -> ProxyState {
        let before = settings
        let wasEnabled = settings.lastEnabled
        var activationAttempted = false
        error = nil
        do {
            var updated = configuration
            if let wireguard {
                if !wireguard.isEmpty {
                    if let message = Data(wireguard.utf8).withUnsafeBytes({ bytes in
                        v2dpi_wireguard_error(bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count)
                    }) {
                        defer { v2dpi_free_string(message) }
                        throw ProxyError(String(cString: message))
                    }
                }
                settings.wireguard = wireguard.isEmpty ? nil : wireguard
            }
            let usesWireGuard = updated.selection.custom?.usesExit("wireguard") == true
            if usesWireGuard {
                guard settings.wireguard != nil else { throw ProxyError("Выберите файл .conf из Proton VPN") }
            }
            updated.name = updated.name.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !updated.name.isEmpty && updated.name.count <= 100 else { throw ProxyError("Название профиля: от 1 до 100 символов") }
            if !updated.key.hasPrefix("recommended:") {
                let taken = (settings.configurations ?? []).contains {
                    $0.key != updated.key && !$0.key.hasPrefix("recommended:") && $0.name.localizedCaseInsensitiveCompare(updated.name) == .orderedSame
                }
                guard !taken && updated.name.localizedCaseInsensitiveCompare("Встроенный профиль") != .orderedSame else {
                    throw ProxyError("Профиль с таким названием уже существует")
                }
            }
            guard updated.selection.networkProfiles?.isEmpty != false else { throw ProxyError("Профиль не должен содержать привязку к сети") }
            try NetworkRuleProfile.validate(updated.selection)
            if refreshPolicy {
                updated.policy = try inspectPolicy(selection: updated.selection, networkKey: nil)
                let validation = try client!.request("validate", port: settings.port, selection: updated.selection)
                guard validation.ok else { throw ProxyError(validation.error ?? "Ошибка проверки конфигурации") }
            }
            let previous = selectedConfiguration
            var configs = settings.configurations ?? []
            if let index = configs.firstIndex(where: { $0.key == updated.key }) { configs[index] = updated }
            else { configs.append(updated) }
            settings.configurations = configs
            if select { settings.selectedProfileID = updated.key }
            let changed = (usesWireGuard && before.wireguard != settings.wireguard) || previous?.key != updated.key || previous?.selection != updated.selection || previous?.fastRetry != updated.fastRetry
            if settings.selectedProfileID == updated.key && changed && wasEnabled {
                activationAttempted = true
                try stop(); try start(allowInstall: false)
            } else if activeConfiguration?.key == updated.key { activeConfiguration = updated }
            try save()
        } catch {
            let failure = error.localizedDescription
            settings = before
            if !activationAttempted {
                self.error = "Конфигурация не применена: " + failure
                return state()
            }
            do {
                try stop(); try save()
                if wasEnabled { try start(allowInstall: false) }
                self.error = "Изменения не применены; восстановлена сохранённая конфигурация. " + failure
            } catch { self.error = failure + ". Восстановление: " + error.localizedDescription }
        }
        return state()
    }

    func networkDidWake(busy: Bool = false) -> ProxyState? {
        recoveryPending = settings.lastEnabled
        logger.notice("System woke; recovery pending=\(self.recoveryPending)")
        guard recoveryPending, !busy else { return nil }
        return refresh()
    }

    func refresh() -> ProxyState {
        if !recoveryPending, let client {
            do {
                let reply = try client.request("status")
                if running && !reply.running {
                    error = reply.error ?? "Прокси остановлен. Проверьте подключение к сети"
                }
                running = reply.running
                priorityIndex = reply.priorityIndex
                youtubeStatus = reply.youtubeStatus
                youtubeExclusions = reply.youtubeExclusions ?? [:]
                if !reply.ok { error = reply.error ?? "Ошибка сетевого помощника" }
            } catch {
                self.client = nil
                running = false
                self.error = error.localizedDescription
                logger.error("Helper status failed: \(error.localizedDescription, privacy: .public)")
            }
        }
        if let trial = liveTrial, !recoveryPending {
            if !running {
                finishTrial()
            } else if trial.deadline <= .now || (try? liveNetwork()) != trial.networkKey {
                expireTrial(trial.id)
            }
        }
        guard settings.lastEnabled, recoveryPending || (!running && Date() >= reconnectAfter) else {
            return state()
        }

        // DarkWake may run this poll before macOS posts didWake. Both paths
        // must wait for a physical route, which can still disappear during start.
        do {
            try connect(allowInstall: false)
            let network = try client!.request("network", timeout: 3)
            running = network.running
            guard network.ok else {
                error = network.error ?? "Ожидание сети"
                return state()
            }
        } catch {
            client = nil
            running = false
            self.error = error.localizedDescription
            return state()
        }
        do {
            if recoveryPending {
                recoveryPending = false
                logger.notice("Restarting local proxy after wake")
                try stop()
            }
            try start(allowInstall: false, automatic: true)
            error = nil
        } catch {
            reconnectAfter = Date().addingTimeInterval(10)
            self.error = error.localizedDescription
        }
        return state()
    }

    func shutdown() {
        // Keep the last chosen state for the next launch, but terminate the
        // running session. EOF is also watched by the privileged service.
        try? stop()
        client = nil
    }
}

@MainActor
final class ProxyModel {
    private(set) var history = ConnectionHistory()
    let probes = ServerProbes()
    private(set) var catalog = RecommendedCatalog()
    private(set) var catalogChecking = false
    private var pendingCatalog = false
    private(set) var catalogError: String?

    private var selectedRecommendationUpdate: RecommendedProfile? {
        catalog.update(for: state.configurations.first { $0.key == state.selectedProfileID })
    }

    var catalogUpdateAvailable: Bool { pendingCatalog || selectedRecommendationUpdate != nil }

    var personalConfigurations: [ProfileConfiguration] {
        state.configurations.filter { !$0.key.hasPrefix("recommended:") }
    }

    // When an update is pending or rejected, share the rules actually in use.
    func documentForSharing(_ entry: RecommendedProfile) throws -> EditableProfileConfiguration {
        if entry.key == state.selectedProfileID, let saved = state.configurations.first(where: { $0.key == entry.key }) {
            return try EditableProfileConfiguration(saved)
        }
        return entry.document
    }

    func checkCatalogUpdates() {
        guard !catalogChecking else { return }
        catalogChecking = true
        pendingCatalog = false
        catalogError = nil
        let directory = service.settingsURL.deletingLastPathComponent()
        Task {
            defer { catalogChecking = false }
            do {
                pendingCatalog = try await Task.detached(priority: .utility) {
                    try RecommendedCatalog.checkForUpdate(directory: directory)
                }.value
            } catch { catalogError = error.localizedDescription }
        }
    }

    private func loadCatalog(applyingUpdate: Bool, routes: ProfileRoutes? = nil) async throws -> RecommendedCatalog {
        let directory = service.settingsURL.deletingLastPathComponent()
        let current = await service.state()
        let saved = current.configurations.first { $0.key == current.selectedProfileID && $0.key.hasPrefix("recommended:") }
            ?? current.configurations.last { $0.key.hasPrefix("recommended:") }
        let key = catalog.profiles.first?.key ?? saved?.key ?? ""
        return try await Task.detached(priority: .utility) {
            try RecommendedCatalog.load(directory: directory, key: key, routes: routes ?? saved?.routes,
                                        applyingUpdate: applyingUpdate)
        }.value
    }

    func probeProton(_ payload: Data) async throws -> Data {
        guard !busy && state.running else { throw ProxyError("Включите подключение V2DPI для проверки") }
        return try await service.protonProbe(payload)
    }

    func configureProfile(_ routes: ProfileRoutes, wireguard: String? = nil, proton: Data? = nil) async throws {
        guard !busy else { throw ProxyError("Дождитесь завершения операции") }
        busy = true
        defer { busy = false }
        let credential: String?
        if let proton { credential = try await service.protonCredential(proton) }
        else { credential = wireguard }
        let next = try await loadCatalog(applyingUpdate: false, routes: routes)
        guard let entry = next.profiles.first else { throw ProxyError("Нет встроенного профиля") }
        if state.enabled { await probes.shutdown() }
        update(await service.useRecommended(entry, copying: false, wireguard: credential))
        if let error = state.error { throw ProxyError(error) }
        catalog = next
    }

    func applyCatalogUpdate() async {
        guard !busy, !catalogChecking, catalogUpdateAvailable else { return }
        busy = true
        catalogChecking = true
        catalogError = nil
        defer { catalogChecking = false; busy = false }
        do {
            if pendingCatalog {
                catalog = try await loadCatalog(applyingUpdate: true)
                pendingCatalog = false
            }
            if state.enabled, selectedRecommendationUpdate != nil { await probes.shutdown() }
            update(await service.applySelectedRecommendation(from: catalog))
        } catch { catalogError = error.localizedDescription }
    }

    func useRecommended(_ entry: RecommendedProfile, copying: Bool = false) {
        guard !busy else { return }
        busy = true
        Task {
            defer { busy = false }
            if state.enabled && !copying { await probes.shutdown() }
            update(await service.useRecommended(entry, copying: copying))
        }
    }

    private(set) var state = ProxyState()
    private(set) var busy = false
    var notice: String?
    private(set) var refreshingSubscription: String?
    private(set) var subscriptionChecksUntil: [String: Date] = [:]
    private(set) var cascade = ServerCascade()
    private(set) var servers: [ProxyServer] = []
    private(set) var priorityServers: [ProxyServer] = []
    private(set) var selectedServer: ProxyServer?

    func refreshServers() {
        do {
            apply(try ServerStore.shared.read())
        } catch { notice = error.localizedDescription }
    }

    private func apply(_ library: ServerLibrary) {
        probes.reconcile(library.servers)
        priorityServers = library.priorityServers
        servers = library.servers
        cascade = library.cascade ?? ServerCascade()
        selectedServer = library.selected
        notice = nil
    }

    func serverInUse(_ id: String?) -> Bool {
        guard state.enabled, let id, state.selection.usesVless else { return false }
        return cascade.enabled ? servers.contains { $0.id == id } : selectedServer?.id == id
    }

    func saveServer(id: String?, name: String, link: String) async throws {
        let inUse = serverInUse(id)
        try await changeServers { library in
            var server: ProxyServer
            if let id {
                guard let existing = library.servers.first(where: { $0.id == id }) else { throw ProxyError("Сервер уже удалён") }
                if link.isEmpty {
                    server = existing
                    let title = name.trimmingCharacters(in: .whitespacesAndNewlines)
                    guard !title.isEmpty else { throw ProxyError("Укажите название сервера") }
                    server.name = title
                } else {
                    guard !inUse else {
                        throw ProxyError("Для замены ссылки сначала выберите другой сервер или выключите V2DPI")
                    }
                    server = try ProxyServer.fromLink(link, name: name, id: id)
                }
            } else {
                server = try ProxyServer.fromLink(link, name: name)
            }
            try library.put(server)
        }
    }

    func removeServer(_ id: String, source: String?) async throws {
        let enabled = state.enabled && state.selection.usesVless
        try await changeServers { try $0.remove(id, source: source, enabled: enabled) }
    }

    func reorderServers(_ ids: [String], source: String?) async throws {
        try await changeServers { library in
            let ordered = try reorderedSubset(library.servers, ids: ids) { server in
                server.subscription == source || source.flatMap { server.otherSubscriptionNames?[$0] } != nil
            }
            if ordered != library.servers {
                try library.setPriority(library.priorityServers.map(\.id))
                library.servers = ordered
            }
        }
    }

    func choose(_ server: ProxyServer) {
        guard !busy, cascade.enabled || server.id != selectedServer?.id else { return }
        busy = true
        Task {
            defer { busy = false }
            update(await service.choose(server))
            refreshServers()
        }
    }
    func setPriority(_ ids: [String]) async throws {
        try await changeServers { try $0.setPriority(ids) }
    }

    func importSubscription(_ source: String) async throws {
        guard !busy else { throw ProxyError("Дождитесь завершения переключения") }
        guard var parts = URLComponents(string: source.trimmingCharacters(in: .whitespacesAndNewlines)),
              ["http", "https"].contains(parts.scheme?.lowercased() ?? ""), parts.host != nil else {
            throw ProxyError("Укажите HTTP- или HTTPS-ссылку на подписку")
        }
        parts.fragment = nil
        guard let url = parts.url else { throw ProxyError("Некорректная ссылка подписки") }
        let sourceID = url.absoluteString
        busy = true
        refreshingSubscription = sourceID
        subscriptionChecksUntil[sourceID] = nil
        notice = nil
        defer { refreshingSubscription = nil; busy = false }
        let nodes = try await ProxyServer.downloadSubscription(url)
        let connected = state.enabled && state.selection.usesVless
        update(await service.changeServers { try $0.replaceSubscription(sourceID, nodes: nodes, connected: connected) })
        if let message = state.error { throw ProxyError(message) }
        apply(try ServerStore.shared.read())
        let expires = Date.now.addingTimeInterval(2)
        subscriptionChecksUntil[sourceID] = expires
        Task { [weak self] in
            try? await Task.sleep(for: .seconds(2))
            if self?.subscriptionChecksUntil[sourceID] == expires {
                self?.subscriptionChecksUntil[sourceID] = nil
            }
        }
    }

    func setAutoSwitch(_ enabled: Bool) async throws {
        guard enabled != cascade.enabled else { return }
        try await changeServers { library in
            library.cascade = ServerCascade(enabled: enabled, serverIDs: library.cascade?.serverIDs)
        }
    }

    private func changeServers(_ mutate: @escaping @Sendable (inout ServerLibrary) throws -> Void) async throws {
        guard !busy else { throw ProxyError("Дождитесь завершения переключения") }
        busy = true
        defer { busy = false }
        update(await service.changeServers(mutate))
        refreshServers()
        if let message = state.error { throw ProxyError(message) }
    }

    var activeReserveID: String? {
        guard state.running, let index = state.priorityIndex, priorityServers.indices.contains(index) else { return nil }
        return priorityServers[index].id
    }

    var reserveStatus: String {
        guard state.running else { return "Автоматическое переключение включено" }
        guard let server = servers.first(where: { $0.id == activeReserveID }) else { return "Ожидание доступного сервера" }
        return "Активен: " + server.name
    }

    func saveConfiguration(_ configuration: ProfileConfiguration) async {
        guard !busy else { return }
        busy = true
        update(await service.saveConfiguration(configuration))
        busy = false
    }

    func importConfiguration(_ document: EditableProfileConfiguration, replacing key: String? = nil) async throws {
        guard !busy else { throw ProxyError("Дождитесь завершения операции") }
        busy = true
        defer { busy = false }
        update(await service.importConfiguration(document, replacing: key))
        if let message = state.error { throw ProxyError(message) }
    }

    func newConfiguration() async -> ProfileConfiguration? {
        guard !busy else { return nil }
        busy = true
        let (state, config) = await service.newConfiguration()
        update(state)
        busy = false
        return config
    }

    func createConfiguration(copying key: String) async -> ProfileConfiguration? {
        guard !busy else { return nil }
        busy = true
        let previous = Set(state.configurations.map(\.key))
        update(await service.createConfiguration(copying: key))
        busy = false
        return state.configurations.first { !previous.contains($0.key) }
    }

    func selectConfiguration(_ key: String) {
        guard !busy, key != state.selectedProfileID else { return }
        busy = true
        Task {
            defer { busy = false }
            if state.enabled { await probes.shutdown() }
            update(await service.selectConfiguration(key))
        }
    }

    func reorderConfigurations(_ ids: [String]) async {
        guard !busy else { return }
        busy = true
        update(await service.reorderConfigurations(ids, catalogKeys: Set(catalog.profiles.map(\.key))))
        busy = false
    }

    func renameConfiguration(_ key: String, to name: String) async {
        guard !busy else { return }
        busy = true
        update(await service.renameConfiguration(key, to: name))
        busy = false
    }

    func removeConfiguration(_ key: String) async {
        guard !busy else { return }
        busy = true
        update(await service.removeConfiguration(key))
        busy = false
    }

    private let service: ProxyService
    private var monitor: Task<Void, Never>?
    private var wakeObserver: AnyCancellable?
    private var liveServer: LiveProfileServer?

    func listenForLiveRequests() {
        do {
            liveServer = try LiveProfileServer(directory: service.settingsURL.deletingLastPathComponent()) { [weak self] request in
                guard let self else { throw ProxyError("V2DPI завершает работу") }
                return try await self.liveRequest(request)
            }
        } catch {
            Logger(subsystem: "com.jellybebra.zapret-cudy", category: "live")
                .error("Live profile commands unavailable: \(error.localizedDescription, privacy: .public)")
        }
    }

    private func liveRequest(_ request: LiveRequest) async throws -> Data {
        guard !busy else { throw ProxyError("V2DPI занят. Повторите команду") }
        busy = true
        defer { busy = false }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        do {
            switch request.command {
            case .status: break
            case .caches:
                return try encoder.encode(await service.liveCaches())
            case .export:
                return try encoder.encode(await service.liveExport())
            case .trial:
                guard let draft = request.draft, let seconds = request.seconds else { throw ProxyError("Нужен профиль и срок пробы") }
                await probes.shutdown()
                try await service.beginTrial(draft, seconds: seconds)
            case .rollback:
                guard let id = request.id else { throw ProxyError("Нужен ID пробы") }
                try await service.rollbackTrial(id)
            case .apply:
                guard !catalogChecking, await service.liveTrial == nil,
                      state.selectedProfileID?.hasPrefix("recommended:") == true else {
                    throw ProxyError("Завершите пробу и выберите встроенный профиль")
                }
                catalogChecking = true
                defer { catalogChecking = false }
                let directory = service.settingsURL.deletingLastPathComponent()
                let pending = try await Task.detached(priority: .utility) {
                    try RecommendedCatalog.checkForUpdate(directory: directory)
                }.value
                catalog = try await loadCatalog(applyingUpdate: pending)
                pendingCatalog = false
                catalogError = nil
                if selectedRecommendationUpdate != nil {
                    if state.enabled { await probes.shutdown() }
                    update(await service.applySelectedRecommendation(from: catalog))
                    if let error = state.error { throw ProxyError(error) }
                }
            }
        } catch {
            update(await service.state())
            throw error
        }
        update(await service.state())
        let trial = await service.liveTrial
        let active = state.running ? state.activeConfiguration : nil
        let status = LiveStatus(running: state.running, builtIn: active?.key.hasPrefix("recommended:") == true,
            youtube: active?.routes?.youtube, catalogRevision: catalog.revision,
            matchesCatalog: catalog.profiles.contains { $0.matches(active) }, trialId: trial?.id,
            remainingSeconds: trial.map { max(0, ContinuousClock.now.duration(to: $0.deadline).components.seconds) })
        return try encoder.encode(status)
    }

    init(service: ProxyService = ProxyService()) {
        self.service = service
        history.record("Запуск V2DPI")
        Task {
            do { catalog = try await loadCatalog(applyingUpdate: false); update(await service.prepareInitialProfile(catalog)) }
            catch { catalogError = error.localizedDescription }
        }
        wakeObserver = NSWorkspace.shared.notificationCenter.publisher(for: NSWorkspace.didWakeNotification)
            .sink { [weak self] _ in
                Task { @MainActor [weak self] in
                    guard let self else { return }
                    self.history.record("Выход из сна")
                    if let refreshed = await self.service.networkDidWake(busy: self.busy), !self.busy {
                        self.update(refreshed)
                    }
                }
            }
        monitor = Task { [weak self] in
            guard let self else { return }
            self.update(await service.state())
            if self.state.enabled { self.history.record("Восстановление соединения при запуске") }
            self.busy = true
            self.update(await service.resume())
            self.busy = false
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 2_000_000_000)
                guard !Task.isCancelled else { break }
                if !self.busy {
                    let refreshed = await service.refresh()
                    if !self.busy { self.update(refreshed) }
                }
            }
        }
    }

    private func update(_ newState: ProxyState) {
        history.transition(from: state, to: newState)
        state = newState
        probes.setFastRetry(newState.fastRetry)
    }

    func youtube(_ action: YouTubeAction) async throws {
        update(try await service.youtube(action))
    }

    func setPort(_ port: UInt16) async {
        guard !busy else { return }
        busy = true
        update(await service.setPort(port))
        busy = false
    }

    var isConnected: Bool {
        get { state.running }
        set {
            guard !busy else { return }
            history.record(newValue ? "Запрошено подключение" : "Запрошено отключение")
            busy = true
            notice = nil
            Task {
                update(await service.setEnabled(newValue))
                busy = false
            }
        }
    }

    func shutdown(completion: @escaping @MainActor () -> Void) {
        busy = true
        liveServer = nil
        wakeObserver?.cancel()
        monitor?.cancel()
        Task { await probes.shutdown(); await service.shutdown(); completion() }
    }
}

// Lists can interleave subscription aliases or catalog and personal profiles.
// Reorder only the displayed slots; a stale list must not remove a newly added item.
private func reorderedSubset<T: Identifiable>(_ items: [T], ids: [String], matching: (T) -> Bool) throws -> [T] where T.ID == String {
    let slots = items.indices.filter { matching(items[$0]) }
    let members = Dictionary(slots.map { (items[$0].id, items[$0]) }, uniquingKeysWith: { first, _ in first })
    guard ids.count == slots.count, Set(ids) == Set(members.keys), members.count == slots.count else {
        throw ProxyError("Список изменился. Повторите перемещение")
    }
    var ordered = items
    for (index, id) in zip(slots, ids) {
        if let item = members[id] { ordered[index] = item }
    }
    return ordered
}
