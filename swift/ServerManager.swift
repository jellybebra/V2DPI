import SwiftUI
import AppKit

struct ServerManager: View {
    @Environment(\.managementSize) private var windowSize
    @Environment(\.interfacePalette) private var palette
    @ObservedObject var model: ProxyModel
    @ObservedObject var finder: FinderModel
    let openSearchSettings: () -> Void
    @State private var manualExpanded = true
    @State private var collapsedSources = Set<String>()
    @ObservedObject private var probes: ServerProbes

    init(model: ProxyModel, finder: FinderModel, openSearchSettings: @escaping () -> Void) {
        self.model = model
        self.finder = finder
        self.openSearchSettings = openSearchSettings
        self.probes = model.probes
    }
    @State private var editing: ProxyServer?
    @State private var formOpen = false
    @State private var deleting: ProxyServer?
    @State private var deletingSource: String?
    @State private var name = ""
    @State private var link = ""
    @State private var message: String?
    @State private var priorityOpen = false
    @State private var priorityDraft: [ProxyServer] = []

    private var groups: [String?: [ProxyServer]] {
        var groups: [String?: [ProxyServer]] = [:]
        for server in model.servers {
            groups[server.subscription, default: []].append(server)
            for (source, _) in server.otherSubscriptionNames ?? [:] {
                groups[source, default: []].append(server)
            }
        }
        return groups
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Серверы").font(.system(size: 25, weight: .semibold)).accessibilityAddTraits(.isHeader)
                Spacer()
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 6) { serverButtons }.fixedSize()
                    HStack(spacing: 6) { serverButtons }.labelStyle(.iconOnly).fixedSize()
                }
            }
            List {
                let groups = self.groups
                let manual = groups[nil] ?? []
                ServerGroupHeader(title: "Мои серверы", expanded: manualExpanded) { manualExpanded.toggle() } actions: {
                    checkButton(manual, label: "Проверить мои серверы")
                }.catalogRow()
                if manualExpanded {
                    if manual.isEmpty { Text("Пока нет добавленных серверов").foregroundStyle(.secondary).catalogRow(nested: true) }
                    else { serverRows(manual, source: nil) }
                }
                ForEach(groups.keys.compactMap { $0 }.sorted(), id: \.self) { source in
                    let servers = groups[source] ?? []
                    let expanded = !collapsedSources.contains(source)
                    let refreshing = model.refreshingSubscription == source
                    let updated = model.subscriptionChecksUntil[source] != nil
                    let refreshLabel = refreshing ? "Обновление подписки…" : (updated ? "Подписка обновлена" : "Обновить подписку")
                    ServerGroupHeader(title: URL(string: source)?.host ?? "Подписка", expanded: expanded) {
                        if expanded { collapsedSources.insert(source) } else { collapsedSources.remove(source) }
                    } actions: {
                        checkButton(servers, label: "Проверить серверы подписки")
                        Button { perform { try await model.importSubscription(source) } } label: {
                            Group {
                                if refreshing { ProgressView().controlSize(.small) }
                                else if updated { Image(systemName: "checkmark").foregroundStyle(.green) }
                                else { Image(systemName: "arrow.clockwise") }
                            }.frame(width: 26, height: 26)
                        }.accessibilityLabel(refreshLabel).help(refreshLabel).disabled(model.working).allowsHitTesting(!model.busy)
                    }.catalogRow()
                    if expanded { serverRows(servers, source: source) }
                }
                FinderGroup(finder: finder, model: model, openSettings: openSearchSettings)
            }.catalogList()
            if !formOpen, let source = model.refreshingSubscription, groups[source] == nil {
                Text("Загрузка подписки…").font(.caption).foregroundStyle(.secondary)
            } else if !formOpen, let info = model.notice ?? message ?? model.state.error {
                Text(info).font(.caption).foregroundStyle(.secondary)
            }
        }

        .sheet(isPresented: $formOpen) {
            VStack(alignment: .leading, spacing: 12) {
                Text(editing == nil ? "Добавить сервер или подписку" : "Изменить сервер").font(.headline)
                TextField("Название сервера", text: $name).textFieldStyle(.roundedBorder)
                if !model.serverInUse(editing?.id) {
                    HStack {
                        SecureField(editing == nil ? "Ссылка VLESS или подписки" : "Новая ссылка vless://", text: $link)
                        Button("Вставить") {
                            if let text = NSPasteboard.general.string(forType: .string) { link = text }
                        }
                    }
                    if editing != nil { Text("Оставьте ссылку пустой, чтобы изменить только название.").font(.caption) }
                }
                HStack {
                    Spacer()
                    Button("Отмена") { closeForm() }.keyboardShortcut(.cancelAction)
                    Button("Сохранить") {
                        perform {
                            if editing == nil, let scheme = URLComponents(string: link.trimmingCharacters(in: .whitespacesAndNewlines))?.scheme?.lowercased(), ["https","http"].contains(scheme) {
                                try await model.importSubscription(link)
                            } else {
                                try await model.saveServer(id: editing?.id, name: name, link: link)
                            }
                            closeForm()
                        }
                    }.keyboardShortcut(.defaultAction).disabled(model.busy)
                }
                if let message { Text(message).font(.caption).foregroundStyle(.red) }
            }.padding(16).frame(width: min(440, windowSize.width - 16))
        }
        .sheet(isPresented: $priorityOpen) {
            VStack(alignment: .leading, spacing: 12) {
                Text("Порядок автопереключения").font(.headline)
                Text("Этот порядок действует только в режиме «Автопереключение». Если текущий сервер перестанет отвечать, V2DPI переключится на первый доступный сервер в списке.").font(.callout).foregroundStyle(.secondary)
                List {
                    ForEach(Array(priorityDraft.enumerated()), id: \.element.id) { index, server in
                        HStack(spacing: 10) {
                            Text(String(index + 1)).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                            Text(server.name).lineLimit(1)
                            Spacer()
                            if let source = server.subscription, let host = URL(string: source)?.host {
                                Text(host).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                            }
                        }
                    }.onMove { priorityDraft.move(fromOffsets: $0, toOffset: $1) }
                }.listStyle(.plain)
                if let message { Text(message).font(.caption).foregroundStyle(.red) }
                HStack {
                    Spacer()
                    Button("Отмена") { priorityOpen = false }.keyboardShortcut(.cancelAction)
                    Button("Сохранить") {
                        perform { try await model.setPriority(priorityDraft.map(\.id)); priorityOpen = false }
                    }.keyboardShortcut(.defaultAction)
                }
            }.disabled(model.busy).padding(16).frame(width: min(440, windowSize.width - 16), height: 320)
        }
        .alert(deletingSource == nil ? "Удалить ручной сервер?" : "Удалить сервер из подписки?", isPresented: Binding(get: { deleting != nil },
            set: { if !$0 { deleting = nil } }), presenting: deleting) { server in
            Button("Удалить", role: .destructive) { perform { try await model.removeServer(server.id, source: deletingSource) } }
            Button("Отмена", role: .cancel) {}
        } message: { server in Text(server.name) }
    }

    // A server can be visible in several groups in the same List.
    private struct CatalogRow: Identifiable {
        struct ID: Hashable {
            let source: String?
            let serverID: String
        }

        let source: String?
        let server: ProxyServer
        var id: ID { ID(source: source, serverID: server.id) }
    }

    private func checkButton(_ servers: [ProxyServer], label: String) -> some View {
        Button { probes.checkAll(servers) } label: {
            Image(systemName: "waveform.path.ecg").frame(width: 26, height: 26)
        }.accessibilityLabel(label).help(label)
            .disabled(servers.isEmpty || servers.contains { probes.results[$0.id] == .checking })
    }

    private func serverRows(_ group: [ProxyServer], source: String?) -> some View {
        ForEach(group.map { CatalogRow(source: source, server: $0) }) { row in
            serverRow(row.server, source: source)
                .catalogRow(nested: source != nil).disabled(model.working)
        }.onMove { offsets, destination in
            guard !model.busy, let from = offsets.first, offsets.count == 1 else { return }
            let target = destination > from ? destination - 1 : destination
            guard let index = model.servers.firstIndex(where: { $0.id == group[target].id }) else { return }
            perform { try await model.moveServer(group[from].id, to: index) }
        }
    }

    private func serverRow(_ server: ProxyServer, source: String?) -> some View {
        let selected = model.cascade.enabled ? model.activeReserveID == server.id : server.id == model.selectedServer?.id
        let title = source.flatMap { server.otherSubscriptionNames?[$0] } ?? server.name
        return ManagementRow(name: title, selected: selected, detail: server.endpointLabel, isServer: true, select: model.cascade.enabled || selected ? nil : { model.choose(server) }) {
            if model.cascade.enabled, let index = model.priorityServers.firstIndex(where: { $0.id == server.id }) {
                Text(index == 0 ? "Основной" : "Резерв \(index)")
                    .font(.caption).foregroundStyle(.secondary)
            }
            switch probes.results[server.id] {
            case .checking: ProgressView().controlSize(.small)
            case .success(let ms): Text("\(ms) мс").font(.caption.monospacedDigit()).foregroundStyle(palette.ink)
            case .failure(let reason): Image(systemName: "exclamationmark.triangle").foregroundStyle(.orange).help(reason)
            case nil: EmptyView()
            }
            if source == server.subscription {
                Button { edit(server) } label: { Image(systemName: "square.and.pencil").frame(width: 24, height: 24) }
                    .buttonStyle(.borderless).help("Редактировать сервер")
                    .accessibilityLabel("Редактировать сервер \(server.name)")
            }
            Menu {
                Button("Удалить…", role: .destructive) {
                    if selected && model.state.enabled && !model.cascade.enabled && server.removingSource(source) == nil {
                        model.notice = "Сначала выберите другой сервер или выключите V2DPI"
                    } else {
                        deletingSource = source
                        deleting = server
                    }
                }
            } label: { Image(systemName: "ellipsis").frame(width: 24, height: 24) }
            .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
            .accessibilityLabel("Действия с сервером \(server.name)")
        }
    }

    @ViewBuilder private var serverButtons: some View {
        Button("Порядок автопереключения", systemImage: "list.number") {
            priorityDraft = model.priorityServers; message = nil; priorityOpen = true
        }.disabled(model.working || model.servers.count < 2).help("Порядок автопереключения")
        Button("Проверить", systemImage: "waveform.path.ecg") {
            probes.checkAll(model.servers)
        }.disabled(probes.isChecking || model.servers.isEmpty).help("Проверить серверы")
        Button("Добавить сервер", systemImage: "plus") { edit(nil) }.disabled(model.working).help("Добавить сервер")
    }

    private func edit(_ server: ProxyServer?) {
        editing = server
        name = server?.name ?? ""
        link = ""
        message = nil
        formOpen = true
    }

    private func closeForm() {
        editing = nil
        name = ""
        link = ""
        message = nil
        formOpen = false
    }

    private func perform(_ action: @escaping () async throws -> Void) {
        message = nil
        model.notice = nil
        Task {
            do { try await action() } catch { message = error.localizedDescription }
        }
    }
}
