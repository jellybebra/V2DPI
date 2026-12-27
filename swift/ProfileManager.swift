import Foundation
import AppKit
import SwiftUI
import UniformTypeIdentifiers

struct NetworkDomainRule: Codable, Equatable, Sendable {
    var domain: String
    var route: String
}

struct NetworkRuleProfile: Codable, Equatable, Identifiable, Sendable {
    var key: String
    var name: String
    var strategy: String
    var ipset: String
    var rules: [NetworkDomainRule]
    var id: String { key }

    static func validate(_ selection: StrategySelection) throws {
        let profiles = selection.networkProfiles ?? []
        guard profiles.count <= 16, Set(profiles.map(\.key)).count == profiles.count,
              try JSONEncoder().encode(selection).count <= 1_100_000 else {
            throw ProxyError("Слишком много профилей или правил")
        }
        for profile in profiles {
            guard profile.key.count == 64, profile.key.allSatisfy({ $0.isHexDigit }),
                  !profile.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  profile.name.utf8.count <= 160, profile.rules.count <= 32,
                  NetworkStrategy.options.contains(where: { $0.id == profile.strategy }),
                  ["none", "cloudflare", "loaded", "any"].contains(profile.ipset) else {
                throw ProxyError("Проверьте имя и настройки профиля")
            }
            guard Set(profile.rules.map(\.domain)).count == profile.rules.count else {
                throw ProxyError("Один домен указан несколько раз")
            }
            for rule in profile.rules {
                let domain = rule.domain
                let labels = domain.split(separator: ".", omittingEmptySubsequences: false)
                guard domain.utf8.count <= 253, labels.count >= 2,
                      labels.allSatisfy({ !$0.isEmpty && $0.count <= 63 && !$0.hasPrefix("-") && !$0.hasSuffix("-") && $0.utf8.allSatisfy { (97...122).contains($0) || (48...57).contains($0) || $0 == 45 } }),
                      !domain.allSatisfy({ $0.isNumber || $0 == "." }),
                      ["direct", "dpi", "vless"].contains(rule.route) else {
                    throw ProxyError("Укажите домен без https://, пути и звёздочки, например example.com")
                }
            }
        }
    }
}

struct NetworkStrategy: Decodable, Identifiable {
    let id: String
    let title: String
    static var options: [NetworkStrategy] {
        let local = NetworkStrategy(id: "local", title: "Локальная")
        guard let url = Bundle.main.resourceURL?.appendingPathComponent("engine/strategies.json"),
              let data = try? Data(contentsOf: url),
              let entries = try? JSONDecoder().decode([NetworkStrategy].self, from: data) else {
            return [local, NetworkStrategy(id: "general-exp", title: "general (EXP)")]
        }
        return [local] + entries
    }
}

struct PolicySnapshot: Codable, Sendable {
    let strategy: String
    let entries: [PolicyEntry]

    func matchesSaved(_ saved: Self) -> Bool {
        guard strategy == saved.strategy, entries.count == saved.entries.count else { return false }
        return zip(entries, saved.entries).allSatisfy { current, old in
            current == old || current.matchesLegacyCapture(old)
        }
    }
}
struct PolicyEntry: Codable, Identifiable, Equatable, Sendable {
    let id: String
    let section: String
    let title: String
    let outcome: String
    let source: String
    let summary: String
    let details: String
    func matches(_ query: String) -> Bool {
        query.isEmpty || [title, outcome, source, summary, details].contains { $0.localizedCaseInsensitiveContains(query) }
    }

    fileprivate func matchesLegacyCapture(_ old: Self) -> Bool {
        guard id == "capture", old.id == id, old.section == section, old.title == title,
              old.outcome == outcome, old.source == source else { return false }
        // Before per-socket interface binding replaced the three global host exclusions,
        // the helper reported them immediately after the reserved 0/8 range.
        let legacyPrefix = ["0.0.0.0/8", "VLESS-сервер /32", "1.1.1.1/32", "8.8.8.8/32"]
        let decoder = JSONDecoder()
        guard var previous = try? decoder.decode([String: ConfigurationValue].self, from: Data(old.details.utf8)),
              let current = try? decoder.decode([String: ConfigurationValue].self, from: Data(details.utf8)),
              case .array(var addresses) = previous["route_exclude_address"],
              addresses.starts(with: legacyPrefix.map(ConfigurationValue.string)) else { return false }
        addresses.removeSubrange(1..<legacyPrefix.count)
        previous["route_exclude_address"] = .array(addresses)
        let oldSummary = "route_exclude_address: " + legacyPrefix.joined(separator: ", ")
        return previous == current && old.summary.replacingOccurrences(of: oldSummary, with: "route_exclude_address: 0.0.0.0/8") == summary
    }
}

private struct NativeRoutes: View {
    @ObservedObject var model: ProxyModel
    let routes: ProfileRoutes
    let telegramAuto: String?

    private var automaticExit: String {
        switch telegramAuto {
        case "direct": "Напрямую"
        case "warp": "WARP"
        case "vless": "VLESS"
        case "dpi": "zapret"
        default: "Без резерва"
        }
    }

    private func binding<T>(_ field: WritableKeyPath<ProfileRoutes, T>) -> Binding<T> {
        Binding(get: { routes[keyPath: field] }, set: { value in
            var next = routes
            next[keyPath: field] = value
            Task {
                do { try await model.configureProfile(next) }
                catch { model.notice = error.localizedDescription }
            }
        })
    }

    private func foreignExit(_ label: String, _ field: WritableKeyPath<ProfileRoutes, String?>) -> some View {
        let current = binding(field)
        return Picker(label, selection: Binding(get: { current.wrappedValue ?? "vless" },
                                                 set: { current.wrappedValue = $0 })) {
            Text("VLESS").tag("vless").disabled(!canVless)
            Text("Proton VPN").tag("proton")
        }.pickerStyle(.segmented)
    }

    private var canVless: Bool { model.cascade.enabled || model.selectedServer != nil }

    private func service(_ label: String, _ field: WritableKeyPath<ProfileRoutes, String>,
                         local: String = "zapret", tag: String = "zapret") -> some View {
        Picker(label, selection: binding(field)) {
            Text(local).tag(tag)
            Text("WARP").tag("warp")
            Text("VLESS").tag("vless").disabled(!canVless)
            Text("Proton VPN").tag("proton")
        }.pickerStyle(.segmented)
    }

    var body: some View {
        VStack(spacing: 10) {
            if !canVless { Text("Для VLESS добавьте или выберите сервер.").font(.caption) }
            foreignExit("ChatGPT", \.chatgpt)
            Button("Загрузить .conf") {
                let panel = NSOpenPanel()
                panel.allowedContentTypes = [UTType(filenameExtension: "conf") ?? .plainText]
                guard panel.runModal() == .OK, let url = panel.url else { return }
                Task {
                    do {
                        let file = try FileHandle(forReadingFrom: url)
                        defer { try? file.close() }
                        guard let data = try file.read(upToCount: 16385), !data.isEmpty,
                              let text = String(data: data, encoding: .utf8) else { throw ProxyError("Не удалось прочитать файл Proton VPN") }
                        try await model.configureProfile(routes, wireguard: text)
                    } catch { model.notice = error.localizedDescription }
                }
            }
            service("YouTube", \.youtube)
            service("Discord", \.discord)
            service("Telegram", \.telegram, local: "WebSocket", tag: "ws")
            if routes.telegram == "ws" {
                Picker("Резерв Telegram", selection: binding(\.telegramFallback)) {
                    Text("Авто · \(automaticExit)").tag(nil as String?).disabled(!canVless && telegramAuto == "vless")
                    Text("Напрямую").tag("direct" as String?)
                    Text("WARP").tag("warp" as String?)
                    Text("VLESS").tag("vless" as String?).disabled(!canVless)
                }.pickerStyle(.segmented)
            }
            service("Instagram", \.meta)
            service("X (Twitter)", \.twitter)
            Picker("Ресурсы, заблокированные РКН", selection: binding(\.other)) {
                Text("zapret").tag("zapret")
                Text("zapret + WARP").tag("mixedWarp")
                Text("WARP").tag("warp")
                Text("zapret + VLESS").tag("mixed").disabled(!canVless)
                Text("VLESS").tag("vless").disabled(!canVless)
                Text("zapret + Proton VPN").tag("mixedProton")
                Text("Proton VPN").tag("proton")
            }
            HStack {
                VStack(alignment: .leading) {
                    Text("Ресурсы, требующие зарубежный IP")
                    Text("Claude, Gemini, Notion и другие").font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                foreignExit("Зарубежный IP", \.foreign).labelsHidden()
            }
            Picker("Трафик РФ", selection: binding(\.ru)) {
                Text("Напрямую").tag("direct" as String?)
                Text("WARP").tag("warp" as String?)
                Text("VLESS").tag("vless" as String?).disabled(!canVless)
                Text("Proton VPN").tag("proton" as String?)
            }.pickerStyle(.segmented)
            service("Остальной трафик", \.remaining, local: "Напрямую", tag: "direct")
        }.padding(10)
    }
}

struct ProfileManager: View {
    @ObservedObject var model: ProxyModel
    @Binding var importing: NativeProfileImport?
    @State private var deleting: ProfileConfiguration?
    @State private var renaming: ProfileConfiguration?
    @State private var name = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Профили").font(.system(size: 25, weight: .semibold)).accessibilityAddTraits(.isHeader)
                Spacer()
                Button("Добавить", systemImage: "plus") { importing = NativeProfileImport() }.disabled(model.busy)
            }
            List {
                if model.catalogUpdateAvailable {
                    Button {
                        Task { await model.applyCatalogUpdate() }
                    } label: {
                        HStack(spacing: 8) {
                            Image(systemName: "arrow.down.to.line").foregroundStyle(Color(nsColor: .linkColor))
                            Text("Доступно обновление правил")
                            Spacer(minLength: 8)
                            Text("Обновить").fontWeight(.semibold).foregroundStyle(Color(nsColor: .linkColor))
                        }
                        .font(.system(size: 12)).padding(.horizontal, 12)
                        .frame(maxWidth: .infinity, minHeight: 36)
                        .background(Color(nsColor: .linkColor).opacity(0.08)).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain).accessibilityLabel("Обновить правила")
                    .disabled(model.busy || model.catalogChecking).catalogRow()
                }
                if let error = model.catalogError {
                    Text(error).font(.caption).foregroundStyle(.secondary).catalogRow()
                }
                ForEach(model.catalog.profiles) { entry in
                    let selected = entry.key == model.state.selectedProfileID
                    ManagementRow(name: "Встроенный профиль", selected: selected, select: selected ? nil : { model.useRecommended(entry) }) {
                        Menu {
                            Button("Экспортировать файл…") { export { try model.documentForSharing(entry) } }
                            Button("Создать копию") { model.useRecommended(entry, copying: true) }
                        } label: { Image(systemName: "ellipsis").frame(width: 24, height: 24) }
                        .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                        .accessibilityLabel("Действия со встроенным профилем")
                    }.catalogRow().disabled(model.busy)
                    if let routes = entry.routes {
                        NativeRoutes(model: model, routes: routes, telegramAuto: entry.telegramAuto)
                            .catalogRow().disabled(model.busy || !selected)
                    }
                }
                if !model.personalConfigurations.isEmpty {
                    Text("Мои профили").font(.headline).catalogRow()
                    ForEach(model.personalConfigurations) { config in
                        let selected = config.key == model.state.selectedProfileID
                        ManagementRow(name: config.name, selected: selected, select: selected ? nil : { model.selectConfiguration(config.key) }) {
                            Menu {
                                Button("Экспортировать файл…") { export { try EditableProfileConfiguration(config) } }
                                Button("Заменить из файла…") { importing = NativeProfileImport(target: config) }
                                Button("Создать копию") {
                                    Task { _ = await model.createConfiguration(copying: config.key) }
                                }.disabled(model.busy)
                                Button("Переименовать…") { name = config.name; renaming = config }
                                Button("Удалить…", role: .destructive) { deleting = config }.disabled(selected)
                            } label: { Image(systemName: "ellipsis").frame(width: 24, height: 24) }
                                .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                                .accessibilityLabel("Действия с профилем \(config.name)")
                        }
                        .catalogRow()
                    }
                    .onMove { offsets, destination in
                        let personal = model.personalConfigurations
                        guard let from = offsets.first, offsets.count == 1 else { return }
                        let target = destination > from ? destination - 1 : destination
                        guard personal.indices.contains(target), let index = model.state.configurations.firstIndex(where: { $0.key == personal[target].key }) else { return }
                        Task { await model.moveConfiguration(personal[from].key, to: index) }
                    }
                }
            }.catalogList().disabled(model.working)
            if let error = model.state.error { Text(error).font(.callout).foregroundStyle(.secondary).textSelection(.enabled) }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .onAppear { model.checkCatalogUpdates() }
        .dropDestination(for: URL.self) { urls, _ in
            guard !model.busy, let file = urls.first, file.isFileURL else { return false }
            let request = NativeProfileImport()
            request.read(file)
            importing = request
            return true
        }
        .sheet(item: $importing) { ProfileFileSheet(model: model, request: $0) }
        .alert("Название профиля", isPresented: Binding(get: { renaming != nil }, set: { if !$0 { renaming = nil } }), presenting: renaming) { original in
            TextField("Название", text: $name)
            Button("Сохранить") {
                Task { await model.renameConfiguration(original.key, to: name) }
            }
            Button("Отмена", role: .cancel) {}
        } message: { _ in }
        .alert("Удалить профиль?", isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }), presenting: deleting) { config in
            Button("Удалить", role: .destructive) { Task { await model.removeConfiguration(config.key) } }
            Button("Отмена", role: .cancel) {}
        } message: { config in Text(config.name) }
    }

    private func export(_ document: () throws -> EditableProfileConfiguration) {
        do {
            let profile = try document()
            let panel = NSSavePanel()
            panel.allowedContentTypes = [.json]
            panel.nameFieldStringValue = profile.name.replacingOccurrences(of: "/", with: "_") + ".json"
            if panel.runModal() == .OK, let url = panel.url {
                try Data(profile.text().utf8).write(to: url, options: .atomic)
            }
        } catch { model.notice = error.localizedDescription }
    }
}

@MainActor
final class NativeProfileImport: ObservableObject, Identifiable {
    let target: ProfileConfiguration?
    @Published private(set) var document: EditableProfileConfiguration?
    @Published var error: String?
    private static let maxBytes = 2 * 1024 * 1024

    init(target: ProfileConfiguration? = nil) { self.target = target }

    private func load(_ source: () throws -> String) {
        do {
            let text = try source().trimmingCharacters(in: .whitespacesAndNewlines.union(CharacterSet(charactersIn: "\u{feff}")))
            guard text.utf8.count <= Self.maxBytes else { throw ProxyError("Размер профиля превышает 2 МиБ.") }
            let unwrapped = text.replacingOccurrences(of: #"(?is)^(?:\x60{3}|~~~)(?:json)?\s*\n(.*?)\n?(?:\x60{3}|~~~)$"#,
                                                      with: "$1", options: .regularExpression)
            document = try EditableProfileConfiguration.parse(unwrapped)
            error = nil
        } catch { document = nil; self.error = error.localizedDescription }
    }

    func read(_ url: URL) {
        load {
            let handle = try FileHandle(forReadingFrom: url)
            defer { try? handle.close() }
            let data = try handle.read(upToCount: Self.maxBytes + 1) ?? Data()
            guard data.count <= Self.maxBytes else { throw ProxyError("Размер файла превышает 2 МиБ.") }
            guard let text = String(data: data, encoding: .utf8) else { throw ProxyError("Сохраните файл в кодировке UTF-8.") }
            return text
        }
    }

    static var clipboardHasProfile: Bool {
        let board = NSPasteboard.general
        if let file = NSURL(from: board), file.isFileURL, file.pathExtension?.lowercased() == "json" { return true }
        let text = board.string(forType: .string)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return ["{", String(repeating: "\u{60}", count: 3), "~~~"].contains { text.hasPrefix($0) }
    }

    func paste() {
        let board = NSPasteboard.general
        if let url = NSURL(from: board), url.isFileURL { read(url as URL) }
        else { load { board.string(forType: .string) ?? "" } }
    }
}

private struct ProfileFileSheet: View {
    @ObservedObject var model: ProxyModel
    @ObservedObject var request: NativeProfileImport
    @Environment(\.dismiss) private var dismiss

    private func chooseFile() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.json]
        panel.canChooseDirectories = false
        if panel.runModal() == .OK, let url = panel.url { request.read(url) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(request.target.map { "Заменить «" + $0.name + "»" } ?? "Добавить профиль")
                .font(.title2.weight(.semibold))
            if let document = request.document {
                let name = request.target?.name ?? ProfileConfiguration.availableName(document.name,
                    among: ["Встроенный профиль"] + model.personalConfigurations.map(\.name))
                Text(document.name).fontWeight(.medium)
                if name != document.name { Text("Будет сохранён как «" + name + "».").foregroundStyle(.secondary) }
                if let target = request.target, model.isConnected, target.key == model.state.selectedProfileID {
                    Text("После замены V2DPI переподключится с этим профилем.").foregroundStyle(.secondary)
                }
                HStack {
                    Button("Другой файл…", action: chooseFile)
                    Spacer()
                    Button(request.target == nil ? "Добавить" : "Заменить") {
                        var named = document
                        named.name = name
                        Task {
                            do { try await model.importConfiguration(named, replacing: request.target?.key); dismiss() }
                            catch { request.error = error.localizedDescription }
                        }
                    }.keyboardShortcut(.defaultAction)
                }
            } else {
                VStack(spacing: 10) {
                    Button("Выбрать файл…", action: chooseFile)
                    Text("Перетащите JSON сюда или вставьте его из буфера обмена.")
                        .font(.callout).foregroundStyle(.secondary)
                }.frame(maxWidth: .infinity, minHeight: 82)
            }
            if let error = request.error { Text(error).font(.callout).foregroundStyle(.red).textSelection(.enabled) }
            HStack { Spacer(); Button("Отмена") { dismiss() }.keyboardShortcut(.cancelAction) }
        }
        .padding(22).frame(width: 440).disabled(model.busy)
        .dropDestination(for: URL.self) { urls, _ in
            guard !model.busy, let file = urls.first, file.isFileURL else { return false }
            request.read(file)
            return true
        }
    }
}
