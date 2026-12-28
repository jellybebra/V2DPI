import Foundation
import Darwin
import Security

struct FinderOptions: Codable {
    var sourceText = ""
    var hasActiveSources: Bool {
        sourceText.split(whereSeparator: \.isNewline).contains {
            let line = $0.trimmingCharacters(in: .whitespaces)
            return !line.isEmpty && !line.hasPrefix("#")
        }
    }
    var countries = ""
    var requireUdp = true
    var continuous = true
    var speedTest: Bool? = false
    var publish = false
    var worker = ""
    var readToken = ""
    var writeToken = ""
    var r2 = false
}

struct FoundServer: Decodable {
    let name: String
    let uri: String
    let country: String
    let exitIp: String
    let latencyMs: Int
    let downloadMbps: Double?
    let uploadMbps: Double?
    let checkedAt: Int
}

struct FinderReport: Decodable {
    var phase = ""
    var candidates = 0
    var tested = 0
    var sourcesFailed = 0
    var servers: [FoundServer] = []
    var publication = ""
    var lastFailure = ""
    var error = ""
    var done = false
}

// Only the read/write credentials go in Keychain. Source lists have the same file protection as saved VLESS servers.
private enum FinderStore {
    static var file: URL { VLESSProfile.directory.appendingPathComponent("finder.json") }
    static var query: [String: Any] {
        [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: (Bundle.main.bundleIdentifier ?? "V2DPI") + ".finder",
         kSecAttrAccount as String: "cloudflare"]
    }
    private static func sourceText(from data: Data) throws -> String {
        let value = data.withUnsafeBytes { bytes in
            v2dpi_finder_source_text(bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count)
        }
        guard let value else { throw ProxyError("Не удалось прочитать список источников") }
        defer { v2dpi_free_string(value) }
        return String(cString: value)
    }

    static func load() throws -> FinderOptions {
        guard FileManager.default.fileExists(atPath: file.path) else {
            return FinderOptions(sourceText: try sourceText(from: Data("{}".utf8)))
        }
        var data = try Data(contentsOf: file)
        if var fields = try JSONSerialization.jsonObject(with: data) as? [String: Any], fields["sourceText"] == nil {
            fields["sourceText"] = try sourceText(from: data)
            data = try JSONSerialization.data(withJSONObject: fields)
        }
        var options = try JSONDecoder().decode(FinderOptions.self, from: data)
        var request = query
        request[kSecReturnData as String] = true
        var item: CFTypeRef?
        let status = SecItemCopyMatching(request as CFDictionary, &item)
        if status == errSecSuccess, let data = item as? Data {
            let keys = try JSONDecoder().decode([String].self, from: data)
            guard keys.count == 2 else { throw ProxyError("Не удалось прочитать ключи подписки") }
            options.readToken = keys[0]; options.writeToken = keys[1]
        } else if status != errSecItemNotFound {
            throw ProxyError("Не удалось открыть ключи подписки в Связке ключей")
        }
        return options
    }

    static func save(_ value: FinderOptions) throws {
        if let message = Data(value.sourceText.utf8).withUnsafeBytes({ bytes in
            v2dpi_finder_source_error(bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count)
        }) {
            defer { v2dpi_free_string(message) }
            throw ProxyError(String(cString: message))
        }
        if !value.readToken.isEmpty || !value.writeToken.isEmpty {
            let data = try JSONEncoder().encode([value.readToken, value.writeToken])
            let fields = [kSecValueData as String: data]
            var status = SecItemUpdate(query as CFDictionary, fields as CFDictionary)
            if status == errSecItemNotFound {
                var item = query
                item[kSecValueData as String] = data
                item[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
                status = SecItemAdd(item as CFDictionary, nil)
            }
            guard status == errSecSuccess else { throw ProxyError("Не удалось сохранить ключи подписки в Связке ключей") }
        } else {
            let status = SecItemDelete(query as CFDictionary)
            guard status == errSecSuccess || status == errSecItemNotFound else { throw ProxyError("Не удалось удалить ключи подписки") }
        }
        var options = value
        options.readToken = ""; options.writeToken = ""
        let directory = VLESSProfile.directory
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        let temp = directory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: temp) }
        guard FileManager.default.createFile(atPath: temp.path, contents: try JSONEncoder().encode(options), attributes: [.posixPermissions: 0o600]),
              rename(temp.path, file.path) == 0 else { throw ProxyError("Не удалось сохранить настройки поиска") }
    }
}

@MainActor
final class FinderModel {
    private(set) var options = FinderOptions()
    private(set) var report = FinderReport()
    private(set) var running = false
    private(set) var message = ""
    private var loaded = false
    private var process: Process?
    private var input: Pipe?

    func load() {
        guard !loaded else { return }
        do { options = try FinderStore.load(); loaded = true } catch { message = error.localizedDescription }
    }

    func loadedOptions() throws -> FinderOptions {
        load()
        guard loaded else { throw ProxyError(message) }
        return options
    }

    func replaceOptions(_ value: FinderOptions) throws {
        _ = try loadedOptions()
        try FinderStore.save(value)
        options = value
        message = "Настройки сохранены"
    }

    func start() {
        guard !running, loaded else { return }
        do {
            try FinderStore.save(options)
            guard let executable = Bundle.main.executableURL else { throw ProxyError("Не найден сетевой компонент") }
            let child = Process(), source = Pipe(), output = Pipe()
            child.executableURL = executable.deletingLastPathComponent().appendingPathComponent("zapret-helper")
            child.arguments = ["--find-servers"]
            child.environment = ["V2DPI_FINDER_DATA": VLESSProfile.directory.path]
            child.standardInput = source; child.standardOutput = output; child.standardError = FileHandle.nullDevice
            let bytes = try JSONEncoder().encode(options) + Data([10])
            try child.run()
            process = child; input = source; running = true; report = FinderReport(); report.phase = "Загрузка источников…"; message = ""
            Task {
                do {
                    try await Task.detached { try source.fileHandleForWriting.write(contentsOf: bytes) }.value
                    for try await line in output.fileHandleForReading.bytes.lines {
                        guard process === child else { break }
                        report = try JSONDecoder().decode(FinderReport.self, from: Data(line.utf8))
                    }
                    if process === child && !report.done { message = "Процесс поиска завершился до получения результата" }
                } catch { if process === child { message = error.localizedDescription } }
                if process === child { finish() }
            }
        } catch { message = error.localizedDescription }
    }

    private func finish() {
        try? input?.fileHandleForWriting.close()
        if let process, process.isRunning {
            if kill(-process.processIdentifier, SIGKILL) != 0 { process.terminate() }
        }
        self.process = nil; input = nil; running = false
    }

    func stop() { if running { finish(); report.phase = "Поиск остановлен"; message = "" } }
}
