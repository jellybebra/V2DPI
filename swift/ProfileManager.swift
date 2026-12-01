import Foundation
import AppKit
import SwiftUI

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

struct ProfileManager: View {
    @ObservedObject var model: ProxyModel
    @State private var editing: ProfileConfiguration?
    @State private var deleting: ProfileConfiguration?
    @State private var renaming: ProfileConfiguration?
    @State private var name = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Профили").font(.system(size: 25, weight: .semibold)).accessibilityAddTraits(.isHeader)
                Spacer()
                Button("Добавить профиль", systemImage: "plus", action: addProfile).disabled(model.busy)
            }
            List {
                HStack {
                    Text("Рекомендуемые").font(.headline)
                    Spacer()
                    if model.catalogChecking { ProgressView().controlSize(.small) }
                    Button("Обновить") { Task { await model.loadCatalog(refresh: true) } }
                        .buttonStyle(.borderless).disabled(model.catalogChecking)
                }.catalogRow()
                if let status = model.catalogStatus {
                    Text(status).font(.caption).foregroundStyle(.secondary).catalogRow()
                }
                ForEach(model.catalog.profiles) { entry in
                    let selected = entry.key == model.state.selectedProfileID
                    ManagementRow(name: entry.document.name, selected: selected, select: selected ? nil : { model.useRecommended(entry) }) {
                        if selected, !entry.matches(model.state.configurations.first { $0.key == entry.key }) {
                            Button("Обновить профиль") { model.useRecommended(entry) }.buttonStyle(.borderless)
                        }
                        Menu {
                            Button("Создать копию") { model.useRecommended(entry, copying: true) }
                        } label: { Image(systemName: "ellipsis").frame(width: 24, height: 24) }
                        .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                        .accessibilityLabel("Действия с профилем " + entry.document.name)
                    }.catalogRow().disabled(model.busy)
                }
                if !model.personalConfigurations.isEmpty {
                    Text("Мои профили").font(.headline).catalogRow()
                    ForEach(model.personalConfigurations) { config in
                        let selected = config.key == model.state.selectedProfileID
                        ManagementRow(name: config.name, selected: selected, select: selected ? nil : { model.selectConfiguration(config.key) }) {
                            Button { editing = config } label: { Image(systemName: "square.and.pencil").frame(width: 24, height: 24) }
                                .buttonStyle(.borderless).help("Редактировать профиль")
                                .accessibilityLabel("Редактировать профиль \(config.name)")
                            Menu {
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
        .sheet(item: $editing) { ConfigurationEditor(model: model, configuration: $0) }
        .alert("Название профиля", isPresented: Binding(get: { renaming != nil }, set: { if !$0 { renaming = nil } }), presenting: renaming) { original in
            TextField("Название", text: $name)
            Button("Сохранить") {
                var config = original; config.name = name; Task { await model.saveConfiguration(config) }
            }
            Button("Отмена", role: .cancel) {}
        } message: { _ in }
        .alert("Удалить профиль?", isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }), presenting: deleting) { config in
            Button("Удалить", role: .destructive) { Task { await model.removeConfiguration(config.key) } }
            Button("Отмена", role: .cancel) {}
        } message: { config in Text(config.name) }
    }

    private func addProfile() {
        Task { editing = await model.newConfiguration() }
    }
}

private struct ConfigurationEditor: View {
    @Environment(\.managementSize) private var windowSize
    @ObservedObject var model: ProxyModel
    @Environment(\.dismiss) private var dismiss
    let configuration: ProfileConfiguration
    @State private var text = ""
    @State private var error: String?
    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Профиль: \(configuration.name)").font(.title2.weight(.semibold))
            Text("Пути к спискам: [списки]/имя.txt.")
                .font(.caption).foregroundStyle(.secondary)
            TextEditor(text: $text).font(.system(size: 12, design: .monospaced))
                .disableAutocorrection(true).border(Color.secondary.opacity(0.3))
                .accessibilityLabel("JSON конфигурации")
            if let message = error ?? model.state.error { Text(message).foregroundStyle(.red).textSelection(.enabled) }
            HStack {
                Menu("Файл") {
                    Button("Открыть файл…") {
                        let panel = NSOpenPanel(); panel.canChooseDirectories = false
                        if panel.runModal() == .OK, let url = panel.url {
                            do { text = try String(contentsOf: url, encoding: .utf8); error = nil }
                            catch { self.error = error.localizedDescription }
                        }
                    }
                    Button("Сохранить в файл…") {
                        let panel = NSSavePanel(); panel.nameFieldStringValue = "v2dpi-configuration.json"
                        if panel.runModal() == .OK, let url = panel.url {
                            do { try Data(text.utf8).write(to: url, options: .atomic); try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path) }
                            catch { self.error = error.localizedDescription }
                        }
                    }
                }.fixedSize()
                Spacer()
                Button("Отмена") { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Применить") {
                    Task {
                        do {
                            let document = try EditableProfileConfiguration.parse(text)
                            let updated = try document.updating(configuration)
                            error = nil
                            await model.saveConfiguration(updated)
                            if model.state.error == nil { dismiss() }
                        } catch { self.error = "Конфигурация не применена: " + error.localizedDescription }
                    }
                }.disabled(model.busy)
            }
        }.padding(16).frame(width: min(720, windowSize.width - 16), height: min(500, windowSize.height - 24))
        .task {
            do { text = try EditableProfileConfiguration(configuration).text() }
            catch { self.error = error.localizedDescription }
        }
    }
}
