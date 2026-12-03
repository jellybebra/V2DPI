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

struct FinderGroup: View {
    @Environment(\.managementSize) private var windowSize
    @Environment(\.interfacePalette) private var palette
    @ObservedObject var finder: FinderModel
    @ObservedObject var model: ProxyModel
    let openSettings: () -> Void

    @State private var expanded = true

    var body: some View {
        ServerGroupHeader(title: "Бесплатные серверы", expanded: expanded) { expanded.toggle() } actions: {
            Button(action: openSettings) {
                Image(systemName: "slider.horizontal.3").frame(width: 26, height: 26)
            }.accessibilityLabel("Параметры поиска").help("Параметры поиска")
            let action = finder.running ? "Остановить поиск" : "Начать поиск"
            Button {
                if finder.running { finder.stop() } else { expanded = true; finder.start() }
            } label: {
                Image(systemName: finder.running ? "stop.fill" : "play.fill").frame(width: 26, height: 26)
            }.disabled(!finder.running && !finder.options.hasActiveSources)
                .accessibilityLabel(action).help(action)
        }.catalogRow()
        if expanded {
            if finder.report.servers.isEmpty || !finder.report.phase.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 7) {
                        if finder.running { ProgressView().controlSize(.mini) }
                        Text(finder.report.phase.isEmpty ? "Нет результатов поиска" : finder.report.phase)
                    }
                    if finder.report.candidates > 0 {
                        Text("Проверено \(finder.report.tested) из \(finder.report.candidates)").monospacedDigit()
                    }
                    if !finder.report.lastFailure.isEmpty { Text(finder.report.lastFailure) }
                    if finder.report.sourcesFailed > 0 { Text("Недоступных или пустых источников: \(finder.report.sourcesFailed)") }
                }.font(.callout).foregroundStyle(.secondary).padding(.vertical, 9).catalogRow(nested: true)
            }
            ForEach(finder.report.servers) { server in
                VStack(spacing: 0) {
                    resultRow(server)
                    Divider().padding(.leading, 38)
                }.catalogRow(nested: true)
            }
            let messages = [finder.report.error, finder.message, finder.report.publication].filter { !$0.isEmpty }
            if !messages.isEmpty {
                Text(messages.joined(separator: " · ")).font(.caption).foregroundStyle(.secondary)
                    .textSelection(.enabled).padding(.vertical, 6).catalogRow(nested: true)
            }
        }
    }

    private func resultRow(_ server: FoundServer) -> some View {
        let added = isSaved(server)
        return HStack(spacing: 8) {
            Text(server.country).font(.system(size: 11, weight: .bold, design: .monospaced))
                .foregroundStyle(palette.ink).frame(width: 30, height: 30)
                .background(palette.selection, in: RoundedRectangle(cornerRadius: 7))
            VStack(alignment: .leading, spacing: 3) {
                Text(server.name).fontWeight(.medium).lineLimit(1)
                Text(server.exitIp).font(.system(size: 11, design: .monospaced)).foregroundStyle(.secondary).lineLimit(1)
                if windowSize.width < 580 { metrics(server) }

            }
            Spacer()
            if windowSize.width >= 580 { metrics(server) }
            Button(added ? "Добавлен" : "Добавить") {
                Task {
                    do {
                        try await model.saveServer(id: nil, name: server.name, link: server.uri)
                        finder.message = ""
                    } catch { finder.message = error.localizedDescription }
                }
            }.disabled(added || model.working).allowsHitTesting(!model.busy)
            Button {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(server.uri, forType: .string)
            } label: { Image(systemName: "doc.on.doc") }
                .buttonStyle(.borderless).accessibilityLabel("Скопировать VLESS-ссылку").help("Скопировать VLESS-ссылку")
        }.padding(.vertical, 8)
    }

    private func metrics(_ server: FoundServer) -> some View {
        VStack(alignment: windowSize.width < 580 ? .leading : .trailing, spacing: 3) {
            Label("\(server.latencyMs) мс", systemImage: "waveform.path.ecg").font(.callout.monospacedDigit())
            if server.downloadMbps != nil || server.uploadMbps != nil {
                Text([server.downloadMbps.map { String(format: "↓ %.1f", $0) },
                      server.uploadMbps.map { String(format: "↑ %.1f", $0) }].compactMap { $0 }.joined(separator: "  ") + " Мбит/с")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
    }

    private func isSaved(_ server: FoundServer) -> Bool {
        guard let parsed = try? ProxyServer.fromLink(server.uri), let id = parsed.identity else { return false }
        return model.servers.contains { $0.identity == id }
    }


}

struct FinderSettingsView: View {
    @ObservedObject var finder: FinderModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    sources(height: 180)
                    Divider().padding(.vertical, 4)
                    subscription
                }.frame(maxWidth: .infinity, alignment: .leading)
                // Leave room inside the scroll viewport for native focus rings.
                .padding(.horizontal, 6)
            }.padding(.horizontal, -6)
                .disabled(finder.running)
            HStack {
                if finder.running { Text("Остановите поиск, чтобы изменить настройки.").font(.caption) }
                else if !finder.message.isEmpty { Text(finder.message).font(.caption).textSelection(.enabled) }
                Spacer()
                Button("Сохранить") { finder.save() }.disabled(finder.running)
            }
        }
    }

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
        searchToggle("Проверять UDP", isOn: $finder.options.requireUdp,
                     detail: "Для голосовых звонков.")
        Toggle("Замер скорости", isOn: Binding(get: {finder.options.speedTest ?? false}, set: {finder.options.speedTest = $0}))
        searchToggle("Непрерывный поиск", isOn: $finder.options.continuous,
                     detail: "Серверы перепроверяются до остановки поиска. Источники обновляются каждые 15 минут.")
    }

    private func searchToggle(_ title: String, isOn: Binding<Bool>, detail: String) -> some View {
        Toggle(isOn: isOn) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                Text(detail).font(.caption).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .accessibilityLabel(title)
        .accessibilityHint(detail)
    }

    @ViewBuilder private var subscription: some View {
        Toggle("Публикация в Cloudflare", isOn: $finder.options.publish)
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
        }
    }
}
