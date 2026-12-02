import CryptoKit
import Foundation

// Only fixed descriptions and numbers enter the shareable history. Helper errors
// and profile documents may contain credentials, addresses and local paths.
struct ConnectionHistory {
    private(set) var events: [String] = []

    mutating func record(_ message: String, at date: Date = Date()) {
        events.append(date.ISO8601Format() + "  " + message)
        if events.count > 40 { events.removeFirst() }
    }

    mutating func transition(from old: ProxyState, to new: ProxyState) {
        if old.selectedProfileID != new.selectedProfileID { record("Изменился выбранный профиль") }
        if old.running != new.running { record(new.running ? "Соединение установлено" : "Соединение закрыто") }
        if let message = new.error, message != old.error { record(Self.failure(message)) }
    }

    static func failure(_ text: String) -> String {
        let message = text.lowercased()
        if message.contains("требует обновления") { return "Требуется обновить сетевой помощник" }
        if message.contains("движок изменился") { return "Профиль требует повторной проверки" }
        if message.contains("dns") || message.contains("doh") { return "Ошибка проверки DNS" }
        if message.contains("https") || message.contains("tls") { return "Ошибка проверки HTTPS/TLS" }
        if message.contains("порт") && message.contains("занят") { return "Локальный порт занят" }
        if message.contains("tun") || message.contains("маршрут") { return "Ошибка настройки маршрута или TUN" }
        if message.contains("помощник") { return "Ошибка связи с сетевым помощником" }
        if message.contains("конфигурац") || message.contains("профил") { return "Ошибка проверки профиля" }
        return "Не удалось выполнить операцию"
    }

    static func profileFingerprint(_ config: ProfileConfiguration) -> String? {
        guard let editable = try? EditableProfileConfiguration(config),
              var document = try? JSONSerialization.jsonObject(with: Data(editable.text().utf8)) as? [String: Any]
        else { return nil }
        document.removeValue(forKey: "name")
        guard let bytes = try? JSONSerialization.data(withJSONObject: document, options: [.sortedKeys, .withoutEscapingSlashes])
        else { return nil }
        return SHA256.hash(data: bytes).prefix(6).map { String(format: "%02x", $0) }.joined()
    }
}

extension ProxyModel {
    func connectionReport(version: String?) -> String {
        let os = ProcessInfo.processInfo.operatingSystemVersion
        let profile = state.configurations.first { $0.key == state.selectedProfileID }
        var lines = [
            "V2DPI \(version ?? "—") · macOS \(os.majorVersion).\(os.minorVersion).\(os.patchVersion)",
            "Время отчёта (UTC): " + Date().ISO8601Format(),
            "Прокси: " + (state.running ? "подключён" : "отключён"),
            "Сохранённое состояние: " + (state.enabled ? "включён" : "выключен"),
            "Профиль: " + (profile.flatMap(ConnectionHistory.profileFingerprint) ?? (profile == nil ? "не выбран" : "выбран")),
            "Выбор сервера: " + (cascade.enabled ? "автоматический" : "ручной"),
        ]
        if let entry = catalog.profiles.first(where: { $0.key == state.selectedProfileID }) {
            lines.append("Профиль из каталога: " + entry.document.name)
        }
        if let error = state.error { lines.append("Последняя ошибка: " + ConnectionHistory.failure(error)) }
        lines += ["", "Последние проверки серверов"]
        if servers.isEmpty { lines.append("Нет серверов") }
        let active = cascade.enabled ? activeReserveID : selectedServer?.id
        for (index, server) in servers.prefix(100).enumerated() {
            let result: String
            switch probes.results[server.id] {
            case .success(let ms): result = "\(ms) мс"
            case .failure(let reason): result = reason.contains("время") || reason.contains("истекло") ? "превышено время ожидания" : "проверка не прошла"
            case .checking: result = "идёт проверка"
            case nil: result = "нет результата"
            }
            lines.append("Сервер \(index + 1)" + (server.id == active ? " (выбран)" : "") + ": " + result)
        }
        if servers.count > 100 { lines.append("Всего серверов: \(servers.count)") }
        lines += ["", "События с запуска приложения (UTC)"] + history.events
        return lines.joined(separator: "\n")
    }
}
