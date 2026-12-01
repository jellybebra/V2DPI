import Foundation
import Darwin

struct ServerCascade: Codable, Equatable, Sendable {
    var enabled = false
    var serverIDs: [String] = []

    func members(in servers: [ProxyServer]) throws -> [ProxyServer] {
        guard Set(serverIDs).count == serverIDs.count else { throw ProxyError("Сервер в списке повторяется") }
        return try serverIDs.map { id in
            guard let server = servers.first(where: { $0.id == id }) else {
                throw ProxyError("Сервер удалён. Проверьте список автоматического переключения")
            }
            return server
        }
    }
}

/// The selected ID and its outbound change together, in one private file.
struct ServerLibrary: Codable {
    var servers: [ProxyServer] = []
    var cascade: ServerCascade?
    var selectedID: String?
    var selected: ProxyServer? { servers.first { $0.id == selectedID } }

    func connectionData() throws -> Data {
        if let cascade, cascade.enabled {
            let members = try cascade.members(in: servers)
            guard (2...3).contains(members.count) else { throw ProxyError("Для автоматического переключения выберите два или три сервера") }
            let nodes = try members.map { try JSONSerialization.jsonObject(with: $0.outbound) }
            return try JSONSerialization.data(withJSONObject: ["priority": nodes])
        }
        guard let selected else { throw ProxyError("Для подключения нужен VLESS-сервер") }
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
        if var saved = cascade, unique.count < servers.count {
            let ids = Dictionary(uniqueKeysWithValues: unique.compactMap { server in server.identity.map { ($0, server.id) } })
            saved.serverIDs = saved.serverIDs.map { id in
                guard let identity = servers.first(where: { $0.id == id })?.identity else { return id }
                return ids[identity] ?? id
            }
            cascade = saved
        }
        servers = unique
    }

    mutating func put(_ server: ProxyServer, select: Bool = false) throws {
        if let identity = server.identity, servers.contains(where: { $0.id != server.id && $0.identity == identity }) {
            throw ProxyError("Такой сервер уже есть в списке")
        }
        if let index = servers.firstIndex(where: { $0.id == server.id }) {
            servers[index] = server
        } else {
            servers.append(server)
        }
        if select || selectedID == nil { selectedID = server.id }
    }

    mutating func remove(_ id: String, enabled: Bool) throws {
        if selectedID == id && enabled && cascade?.enabled != true {
            throw ProxyError("Сначала выберите другой сервер или выключите V2DPI")
        }
        if cascade?.serverIDs.contains(id) == true {
            guard cascade?.enabled != true else { throw ProxyError("Сначала уберите сервер из списка автоматического переключения") }
            cascade?.serverIDs.removeAll { $0 == id }
        }
        servers.removeAll { $0.id == id }
        if selectedID == id { selectedID = servers.first?.id }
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
