import Foundation

struct ProfileConfiguration: Codable, Identifiable, Sendable {
    var key: String
    var name: String
    var fastRetry: Bool
    var selection: StrategySelection
    // Exact generated routing, DNS, DPI arguments and list contents. Startup
    // verifies it against the installed engine; updates cannot silently change it.
    var policy: PolicySnapshot
    var routes: ProfileRoutes?
    var id: String { key }
    var displayName: String { key.hasPrefix("recommended:") ? "Встроенный профиль" : name }
    var needsInitialValidation: Bool {
        key.hasPrefix("recommended:") && policy.strategy.isEmpty && policy.entries.isEmpty
    }

    func copied(to key: String, name: String) -> Self {
        var copy = self
        copy.key = key; copy.name = name
        copy.routes = nil
        copy.selection.networkProfiles = selection.networkProfiles?.map {
            var p = $0; p.key = key; p.name = name; return p
        }
        return copy
    }
    static func availableName(_ name: String, among names: [String]) -> String {
        let base = name.trimmingCharacters(in: .whitespacesAndNewlines)
        if !names.contains(where: { $0.localizedCaseInsensitiveCompare(base) == .orderedSame }) { return base }
        return copyName(base, among: names)
    }
    static func copyName(_ name: String, among names: [String]) -> String {
        let base = name.replacingOccurrences(of: #" \(\d+\)$"#, with: "", options: .regularExpression)
        var number = 2
        while true {
            let suffix = " (\(number))"
            let candidate = String(base.prefix(100 - suffix.count)) + suffix
            if !names.contains(where: { $0.localizedCaseInsensitiveCompare(candidate) == .orderedSame }) {
                return candidate
            }
            number += 1
        }
    }
}

indirect enum ConfigurationValue: Codable, Equatable, Sendable {
    case object([String: ConfigurationValue]), array([ConfigurationValue]), string(String), number(Double), bool(Bool), null
    init(from decoder: Decoder) throws {
        let c = try decoder.singleValueContainer()
        if c.decodeNil() { self = .null }
        else if let v = try? c.decode(Bool.self) { self = .bool(v) }
        else if let v = try? c.decode(String.self) { self = .string(v) }
        else if let v = try? c.decode(Double.self) { self = .number(v) }
        else if let v = try? c.decode([String: ConfigurationValue].self) { self = .object(v) }
        else { self = .array(try c.decode([ConfigurationValue].self)) }
    }
    func encode(to encoder: Encoder) throws {
        var c = encoder.singleValueContainer()
        switch self {
        case .object(let v): try c.encode(v)
        case .array(let v): try c.encode(v)
        case .string(let v): try c.encode(v)
        case .number(let v): try c.encode(v)
        case .bool(let v): try c.encode(v)
        case .null: try c.encodeNil()
        }
    }
}
struct CustomPolicyConfiguration: Codable, Equatable, Sendable {
    var telegramWsFallback: String? = nil
    var youtubeStartupRetry: Bool? = nil
    var routing: ConfigurationValue
    var dns: ConfigurationValue
    var dpiArguments: [String]
    var lists: [String: String]
}

extension CustomPolicyConfiguration {
    mutating func applyServerlessBuiltIn() throws {
        let data = try JSONEncoder().encode(routing)
        let result = data.withUnsafeBytes { bytes in
            v2dpi_serverless_builtin(bytes.bindMemory(to: UInt8.self).baseAddress, data.count)
        }
        guard let result else { throw ProxyError("Не удалось подготовить маршруты без сервера") }
        defer { v2dpi_free_string(result) }
        routing = try JSONDecoder().decode(ConfigurationValue.self, from: Data(String(cString: result).utf8))
    }

    func usesExit(_ tag: String) -> Bool {
        var policy = ["routing": routing, "dns": dns]
        if let telegramWsFallback { policy["telegramWsFallback"] = .string(telegramWsFallback) }
        guard let data = try? JSONEncoder().encode(policy) else { return false }
        return data.withUnsafeBytes { bytes in
            v2dpi_uses_exit(bytes.bindMemory(to: UInt8.self).baseAddress, data.count, tag)
        }
    }
}

struct EditableProfileConfiguration: Codable, Equatable, Sendable {
    var telegramWsFallback: String? = nil
    var youtubeStartupRetry: Bool? = nil
    var name: String
    var fastRetry: Bool
    var routing: ConfigurationValue
    var dns: ConfigurationValue
    var dpiArguments: [String]
    var lists: [String: String]

    init(_ saved: ProfileConfiguration) throws {
        name = saved.displayName; fastRetry = saved.fastRetry
        if let custom = saved.selection.custom {
            telegramWsFallback = custom.telegramWsFallback
            youtubeStartupRetry = custom.youtubeStartupRetry
            routing = custom.routing; dns = custom.dns; dpiArguments = custom.dpiArguments; lists = custom.lists
            return
        }
        func value(_ text: String) throws -> ConfigurationValue { try JSONDecoder().decode(ConfigurationValue.self, from: Data(text.utf8)) }
        let entries = saved.policy.entries
        let routeRules = try entries.filter { $0.section == "Маршрутизация" && $0.id != "route-final" }.map { try value($0.details) }
        guard let final = entries.first(where: { $0.id == "route-final" }), case .object(let finalFields) = try value(final.details), let outbound = finalFields["outbound"] else { throw ProxyError("Не найден маршрут по умолчанию") }
        routing = .object(["rules": .array(routeRules), "final": outbound, "default_domain_resolver": .string("direct-doh")])
        guard let defaults = entries.first(where: { $0.id == "dns-default" }), case .object(var dnsFields) = try value(defaults.details) else { throw ProxyError("Не найден снимок DNS") }
        dnsFields["rules"] = .array(try entries.filter { $0.section == "DNS" && $0.id != "dns-default" }.map { try value($0.details) })
        dns = .object(dnsFields)
        dpiArguments = []
        for entry in entries.filter({ $0.section == "DPI" }) {
            if !dpiArguments.isEmpty { dpiArguments.append("--new") }
            dpiArguments += entry.details.split(separator: "\n").map(String.init)
        }
        lists = Dictionary(uniqueKeysWithValues: entries.filter { $0.section == "Списки DPI" }.map { ($0.title, $0.details) })
    }
    func updating(_ saved: ProfileConfiguration) throws -> ProfileConfiguration {
        guard !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw ProxyError("Укажите имя") }
        var result = saved
        result.name = name; result.fastRetry = fastRetry
        result.selection.custom = CustomPolicyConfiguration(telegramWsFallback: telegramWsFallback, youtubeStartupRetry: youtubeStartupRetry == true ? true : nil, routing: routing, dns: dns, dpiArguments: dpiArguments, lists: lists)
        result.selection.networkProfiles = nil
        return result
    }
    static func parse(_ text: String) throws -> Self {
        let data = Data(text.utf8)
        guard data.count <= 1_100_000, let fields = try JSONSerialization.jsonObject(with: data) as? [String: Any] else { throw ProxyError("Нужен JSON-объект до 1 МБ") }
        let known: Set<String> = ["name", "fastRetry", "telegramWsFallback", "youtubeStartupRetry", "routing", "dns", "dpiArguments", "lists"]
        let unknown = Set(fields.keys).subtracting(known)
        guard unknown.isEmpty else { throw ProxyError("Неизвестные поля: " + unknown.sorted().joined(separator: ", ")) }
        return try JSONDecoder().decode(Self.self, from: data)
    }
    func text() throws -> String {
        let encoder = JSONEncoder(); encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
        return String(decoding: try encoder.encode(self), as: UTF8.self)
    }
}

struct ProfileRoutes: Codable, Equatable, Sendable {
    struct Rkn: Codable, Equatable, Sendable {
        var withZapret: String
        var withoutZapret: String
    }

    var myRules: [ConfigurationValue]?
    var scope: String? // Forward older mode selections to the catalog for migration.
    var wireguardVia: String?
    var chatgpt: String?
    var foreign: String?
    var ru: String?
    var youtube: String
    var discord: String
    var telegram: String
    var telegramFallback: String?
    var meta: String
    var twitter: String
    var other: String? // Forward the previous combined selection for migration.
    var rkn: Rkn?
    var remaining: String
}

struct RecommendedProfile: Decodable, Identifiable, Sendable {
    let id: String
    let document: EditableProfileConfiguration
    var routes: ProfileRoutes?
    var key: String { "recommended:" + id }

    func matches(_ saved: ProfileConfiguration?) -> Bool {
        guard let saved, saved.key == key, var installed = try? EditableProfileConfiguration(saved),
              (installed.youtubeStartupRetry == true) == (document.youtubeStartupRetry == true) else { return false }
        // Old snapshots carried the catalog template's name. Only a change
        // to the actual rules should trigger an update.
        installed.name = document.name
        // Storage omits the optional flag when it is false.
        installed.youtubeStartupRetry = document.youtubeStartupRetry
        return installed == document
    }
}

struct RecommendedCatalog: Decodable, Sendable {
    var revision: UInt64 = 0
    var profiles: [RecommendedProfile] = []

    func update(for selected: ProfileConfiguration?) -> RecommendedProfile? {
        guard let selected, let entry = profiles.first(where: { $0.key == selected.key }),
              !entry.matches(selected) else { return nil }
        return entry
    }

    static func load(directory: URL, key: String, routes: ProfileRoutes?, applyingUpdate: Bool) throws -> Self {
        struct BuiltIn: Decodable {
            let revision: UInt64
            var entry: RecommendedProfile
            let routes: ProfileRoutes
        }
        let selection = try routes.map { try JSONEncoder().encode($0) }
        var built: BuiltIn = try run(applyingUpdate ? "catalog-configure-apply" : "catalog-configure",
                                     directory: directory, arguments: [selection == nil ? key : "-"], input: selection)
        built.entry.routes = built.routes
        return Self(revision: built.revision, profiles: [built.entry])
    }

    static func checkForUpdate(directory: URL) throws -> Bool {
        try run("catalog-check", directory: directory)
    }

    private static func run<T: Decodable>(_ command: String, directory: URL, arguments: [String] = [], input: Data? = nil) throws -> T {
        let process = Process(), output = Pipe(), errors = Pipe()
        process.executableURL = Bundle.main.executableURL?.deletingLastPathComponent().appendingPathComponent("v2dpi-update")
        process.arguments = [command, directory.path] + arguments
        process.standardOutput = output
        process.standardError = errors
        let pipe = Pipe()
        if input != nil { process.standardInput = pipe }
        try process.run()
        if let input {
            try pipe.fileHandleForWriting.write(contentsOf: input)
            try pipe.fileHandleForWriting.close()
        }
        let data = output.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        guard process.terminationStatus == 0 else {
            let message = String(decoding: errors.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
            throw ProxyError(message.trimmingCharacters(in: .whitespacesAndNewlines))
        }
        return try JSONDecoder().decode(T.self, from: data)
    }
}
