import AppKit
import Darwin
import Security
import SwiftUI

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

struct FoundServer: Decodable, Identifiable {
    let name: String
    let uri: String
    let country: String
    let exitIp: String
    let latencyMs: Int
    let downloadMbps: Double?
    let uploadMbps: Double?
    let checkedAt: Int
    var id: String { uri }

    var connectionDetails: String {
        var fields = [country, exitIp, "\(latencyMs) мс"]
        if let downloadMbps { fields.append(String(format: "↓ %.1f Мбит/с", downloadMbps)) }
        if let uploadMbps { fields.append(String(format: "↑ %.1f Мбит/с", uploadMbps)) }
        return fields.joined(separator: " · ")
    }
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
final class FinderModel: ObservableObject {
    @Published var options = FinderOptions()
    @Published private(set) var report = FinderReport()
    @Published private(set) var running = false
    @Published var message = ""
    private var loaded = false
    private var process: Process?
    private var input: Pipe?

    func load() {
        guard !loaded else { return }
        do { options = try FinderStore.load(); loaded = true } catch { message = error.localizedDescription }
    }

    func save() {
        guard loaded else { return }
        do { try FinderStore.save(options); message = "Настройки сохранены" }
        catch { message = error.localizedDescription }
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

extension ProxyModel {
    func useFoundServers(_ results: [FoundServer]) async throws {
        guard !busy else { throw ProxyError("Дождитесь завершения переключения") }
        let cutoff = Int(Date().timeIntervalSince1970) - 100
        let fresh = results.filter { $0.checkedAt >= cutoff }.prefix(3)
        guard fresh.count >= 2 else { throw ProxyError("Для переключения нужны два недавно проверенных сервера") }
        var ids: [String] = []
        try ServerStore.shared.change { library in
            for result in fresh {
                let node = try ProxyServer.fromLink(result.uri, name: result.name)
                if let identity = node.identity, let existing = library.servers.first(where: { $0.identity == identity }) {
                    ids.append(existing.id)
                } else {
                    try library.put(node)
                    ids.append(node.id)
                }
            }
        }
        refreshServers()
        await configureCascade(ServerCascade(enabled: true, serverIDs: ids))
        if let error = state.error { throw ProxyError(error) }
    }
}

struct FinderView: View {
    @ObservedObject var finder: FinderModel
    @ObservedObject var model: ProxyModel
    @State private var tab = 0

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                Picker("Раздел", selection: $tab) {
                    Text("Серверы").tag(0); Text("Источники").tag(1); Text("Подписка").tag(2)
                }.pickerStyle(.segmented).labelsHidden().fixedSize()
                Spacer()
                Button(finder.running ? "Остановить" : "Начать поиск") {
                    if finder.running { finder.stop() } else { finder.start(); if finder.running { tab = 0 } }
                }.keyboardShortcut(.defaultAction)
                    .disabled(!finder.running && !finder.options.hasActiveSources)
            }.padding(16)
            Divider()
            if tab == 0 { results }
            else {
                GeometryReader { area in
                    ScrollView {
                        VStack(alignment: .leading, spacing: 10) {
                            if tab == 1 { sources(height: max(160, area.size.height - 198)) }
                            else { subscription }
                        }.frame(maxWidth: .infinity, alignment: .leading).padding(16)
                    }
                }.disabled(finder.running)
                Divider()
                HStack { Spacer(); Button("Сохранить") { finder.save() }.disabled(finder.running) }
                    .padding(.horizontal, 16).padding(.vertical, 10)
            }
            if !finder.report.error.isEmpty || !finder.message.isEmpty || !finder.report.publication.isEmpty || (tab != 0 && finder.running) {
                Divider()
                Text([finder.report.error, finder.message, finder.report.publication,
                      tab != 0 && finder.running ? "Остановите поиск, чтобы изменить настройки." : ""].filter { !$0.isEmpty }.joined(separator: " · "))
                    .font(.caption).foregroundStyle(.secondary).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading).padding(12)
            }
        }.frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    @ViewBuilder private var results: some View {
        if finder.report.servers.isEmpty {
            emptyResults
        } else {
            VStack(alignment: .leading, spacing: 10) {
                resultsHeader
                ScrollView {
                    VStack(spacing: 0) {
                        ForEach(finder.report.servers) { server in
                            resultRow(server)
                            Divider()
                        }
                    }
                }
            }.padding(16).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        }
    }

    private var emptyResults: some View {
        VStack(spacing: 10) {
            if finder.running { ProgressView().controlSize(.small) }
            else { Image(systemName: "binoculars").font(.system(size: 32)).foregroundStyle(.secondary) }
            Text(finder.report.phase.isEmpty ? "Пока нет проверенных серверов" : finder.report.phase).font(.headline)
            Text(finder.report.phase.isEmpty ? "Запустите поиск по подпискам или добавьте свои VLESS-ссылки." : progress)
                .font(.callout).foregroundStyle(.secondary).multilineTextAlignment(.center)
            if !finder.report.lastFailure.isEmpty { Text(finder.report.lastFailure).font(.caption).foregroundStyle(.secondary).lineLimit(2) }
            if finder.report.sourcesFailed > 0 { Text("Недоступных или пустых источников: \(finder.report.sourcesFailed)").font(.caption) }
            if !finder.running { Button("Настроить источники") { tab = 1 } }
        }.padding(20).frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var resultsHeader: some View {
        HStack {
            Text(progress).font(.caption).foregroundStyle(.secondary)
            Spacer()
            if finder.report.servers.count >= 2 {
                Button("Использовать для переключения") {
                    Task {
                        do {
                            try await model.useFoundServers(finder.report.servers)
                            finder.message = "Список автоматического переключения обновлён"
                        } catch { finder.message = error.localizedDescription }
                    }
                }.disabled(model.busy).help("Заменить список автоматического переключения первыми тремя проверенными серверами")
            }
        }
    }

    private func resultRow(_ server: FoundServer) -> some View {
        let added = isSaved(server)
        return HStack {
            VStack(alignment: .leading, spacing: 3) {
                Text(server.name).fontWeight(.medium).lineLimit(1)
                Text(server.connectionDetails).font(.caption).foregroundStyle(.secondary)
            }
            Spacer()
            Button(added ? "Добавлен" : "Добавить") {
                do {
                    try model.saveServer(id: nil, name: server.name, link: server.uri)
                    finder.message = ""
                } catch { finder.message = error.localizedDescription }
            }.disabled(added || model.busy)
            Button {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(server.uri, forType: .string)
            } label: { Image(systemName: "doc.on.doc") }
                .buttonStyle(.borderless).accessibilityLabel("Скопировать VLESS-ссылку").help("Скопировать VLESS-ссылку")
        }.padding(.vertical, 8)
    }

    private func isSaved(_ server: FoundServer) -> Bool {
        guard let parsed = try? ProxyServer.fromLink(server.uri), let id = parsed.identity else { return false }
        return model.servers.contains { $0.identity == id }
    }

    private var progress: String { "Проверено \(finder.report.tested) из \(finder.report.candidates) · Готово \(finder.report.servers.count)" }

    @ViewBuilder private func sources(height: CGFloat) -> some View {
        Text("Подписки и VLESS-ссылки").font(.headline)
        TextEditor(text: $finder.options.sourceText)
            .font(.system(.body, design: .monospaced)).autocorrectionDisabled()
            .scrollContentBackground(.hidden).padding(6).frame(height: height)
            .background(.background, in: RoundedRectangle(cornerRadius: 6))
            .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.quaternary))
            .accessibilityLabel("Подписки и VLESS-ссылки")
            .onChange(of: finder.options.sourceText) { _, _ in finder.message = "" }
        Text("Одна ссылка на строку. Чтобы отключить ссылку, поставьте # в начале строки.")
            .font(.caption).foregroundStyle(.secondary)
        TextField("Страны выхода, например DE, NL (пусто — любые)", text: $finder.options.countries).textFieldStyle(.roundedBorder)
        Toggle("Требовать рабочий UDP", isOn: $finder.options.requireUdp)
        Toggle("Измерять скорость загрузки и отдачи", isOn: Binding(get: {finder.options.speedTest ?? false}, set: {finder.options.speedTest = $0}))
        Toggle("Продолжать поиск и перепроверять серверы", isOn: $finder.options.continuous)
    }

    @ViewBuilder private var subscription: some View {
        Toggle("Публиковать проверенные серверы в Cloudflare", isOn: $finder.options.publish)
        if finder.options.publish {
            TextField("HTTPS-адрес Worker", text: $finder.options.worker).textFieldStyle(.roundedBorder)
            SecureField("Ключ записи", text: $finder.options.writeToken).textFieldStyle(.roundedBorder)
            SecureField("Ключ чтения", text: $finder.options.readToken).textFieldStyle(.roundedBorder)
            Picker("Хранилище Worker", selection: $finder.options.r2) {
                Text("Workers KV").tag(false); Text("R2").tag(true)
            }.fixedSize()
            Button("Скопировать ссылку подписки") {
                let base = finder.options.worker.trimmingCharacters(in: CharacterSet(charactersIn: "/ "))
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(base + "/s/" + finder.options.readToken, forType: .string)
            }.disabled(finder.options.readToken.count != 43 || !finder.options.worker.hasPrefix("https://"))
        } else {
            Text("При включении V2DPI обновляет приватную ссылку вашего Worker, пока работает поиск.").foregroundStyle(.secondary)
        }
    }
}
