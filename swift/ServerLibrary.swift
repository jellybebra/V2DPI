import Foundation
import Darwin

struct ServerCascade: Codable, Equatable, Sendable {
    var enabled = false
    var serverIDs: [String]?
}

/// The selected ID and its outbound change together, in one private file.
struct ServerLibrary: Codable, Equatable, Sendable {
    var servers: [ProxyServer] = []
    var cascade: ServerCascade?
    var selectedID: String?
    var selected: ProxyServer? { servers.first { $0.id == selectedID } }

    var routeOutbounds: [Data] {
        if cascade?.enabled == true { return priorityServers.map(\.outbound) }
        return selected.map { [$0.outbound] } ?? []
    }

    var priorityServers: [ProxyServer] {
        let byID = Dictionary(servers.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        var seen = Set<String>()
        let ordered = (cascade?.serverIDs ?? []).compactMap { id in
            seen.insert(id).inserted ? byID[id] : nil
        }
        return ordered + servers.filter { !seen.contains($0.id) }
    }

    mutating func setPriority(_ ids: [String]) throws {
        guard ids.count == servers.count, Set(ids) == Set(servers.map(\.id)) else {
            throw ProxyError("Список серверов изменился. Откройте приоритет заново")
        }
        cascade = ServerCascade(enabled: cascade?.enabled ?? false, serverIDs: ids)
    }

    mutating func replaceSubscription(_ source: String, nodes: [ProxyServer], connected: Bool) throws {
        var incoming = Dictionary(nodes.compactMap { node in node.identity.map { ($0, node) } },
                                  uniquingKeysWith: { first, _ in first })
        var updated: [ProxyServer] = []
        for old in servers {
            if let key = old.identity, let node = incoming.removeValue(forKey: key) {
                if old.subscription == source {
                    updated.append(ProxyServer(id: old.id, name: node.name, outbound: node.outbound,
                                               subscription: source, otherSubscriptionNames: old.otherSubscriptionNames))
                } else {
                    var shared = old
                    var names = old.otherSubscriptionNames ?? [:]
                    names[source] = node.name
                    shared.otherSubscriptionNames = names
                    updated.append(shared)
                }
            } else if let kept = old.removingSource(source) {
                updated.append(kept)
            } else if connected && cascade?.enabled != true && old.id == selectedID {
                throw ProxyError("Подписка больше не содержит активный сервер. Выберите другой сервер")
            }
        }
        for var node in nodes {
            guard let key = node.identity, incoming.removeValue(forKey: key) != nil else { continue }
            node.subscription = source
            updated.append(node)
        }
        servers = updated
        let remainingIDs = Set(updated.map(\.id))
        cascade?.serverIDs?.removeAll { !remainingIDs.contains($0) }
        if selected == nil { selectedID = servers.first?.id }
        if servers.count < 2 { cascade?.enabled = false }
    }

    func connectionData() throws -> Data {
        if let cascade, cascade.enabled {
            guard servers.count >= 2 else { throw ProxyError("Для автопереключения нужны хотя бы два сервера") }
            let nodes = try priorityServers.map { try JSONSerialization.jsonObject(with: $0.outbound) }
            return try JSONSerialization.data(withJSONObject: ["priority": nodes])
        }
        guard let selected else { return Data(#"{"serverless":true}"#.utf8) }
        return selected.outbound
    }

    mutating func mergeDuplicateServers() {
        var positions: [String: Int] = [:]
        var unique: [ProxyServer] = []
        for server in servers {
            if let identity = server.identity {
                if let index = positions[identity] {
                    if server.id == selectedID { unique[index] = server }
                    continue
                }
                positions[identity] = unique.count
            }
            unique.append(server)
        }
        servers = unique
        if servers.count < 2 { cascade?.enabled = false }
    }

    mutating func put(_ server: ProxyServer, select: Bool = false) throws {
        if let identity = server.identity, servers.contains(where: { $0.id != server.id && $0.identity == identity }) {
            throw ProxyError("Такой сервер уже есть в списке")
        }
        if let index = servers.firstIndex(where: { $0.id == server.id }) {
            let previous = servers[index]
            servers[index] = server
            if previous.identity == server.identity {
                servers[index].otherSubscriptionNames = previous.otherSubscriptionNames
            } else if let shared = previous.removingSource(previous.subscription) {
                servers.append(ProxyServer(id: UUID().uuidString, name: shared.name, outbound: shared.outbound,
                                           subscription: shared.subscription, otherSubscriptionNames: shared.otherSubscriptionNames))
            }
        } else {
            servers.append(server)
        }
        if select || selectedID == nil { selectedID = server.id }
    }

    mutating func remove(_ id: String, source: String? = nil, enabled: Bool) throws {
        guard let index = servers.firstIndex(where: { $0.id == id }) else { return }
        if let kept = servers[index].removingSource(source) {
            servers[index] = kept
            return
        }
        if selectedID == id && enabled && cascade?.enabled != true {
            throw ProxyError("Сначала выберите другой сервер или выключите V2DPI")
        }
        servers.removeAll { $0.id == id }
        cascade?.serverIDs?.removeAll { $0 == id }
        if selectedID == id { selectedID = servers.first?.id }
        if servers.count < 2 { cascade?.enabled = false }
    }
}

struct ServerStore {
    static let shared = ServerStore(directory: VLESSProfile.directory)
    let directory: URL
    private static let lock = NSLock()
    private var file: URL { directory.appendingPathComponent("servers.json") }

    func read() throws -> ServerLibrary {
        try Self.lock.withLock { try load() }
    }

    @discardableResult
    func change(_ mutate: (inout ServerLibrary) throws -> Void) throws -> ServerLibrary {
        try Self.lock.withLock {
            var library = try load()
            try mutate(&library)
            try write(library)
            return library
        }
    }

    private func load() throws -> ServerLibrary {
        if FileManager.default.fileExists(atPath: file.path) {
            var library = try JSONDecoder().decode(ServerLibrary.self, from: Data(contentsOf: file))
            library.mergeDuplicateServers()
            return library
        }
        // Only the application's own earlier formats are eligible for migration.
        let selection = directory.appendingPathComponent("selected-server.json")
        let profile = directory.appendingPathComponent("vless.json")
        var library = ServerLibrary()
        if FileManager.default.fileExists(atPath: selection.path) {
            try library.put(JSONDecoder().decode(ProxyServer.self, from: Data(contentsOf: selection)))
        } else if FileManager.default.fileExists(atPath: profile.path) {
            let active = ProxyServer(id: UUID().uuidString, name: "Текущий сервер", outbound: try Data(contentsOf: profile))
            try library.put(active)
        }
        try write(library)
        return library
    }

    private func write(_ library: ServerLibrary) throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true,
                                                attributes: [.posixPermissions: 0o700])
        let temp = directory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: temp) }
        let data = try JSONEncoder().encode(library)
        guard FileManager.default.createFile(atPath: temp.path, contents: data, attributes: [.posixPermissions: 0o600]),
              rename(temp.path, file.path) == 0 else { throw ProxyError("Не удалось сохранить список серверов") }
    }
}
