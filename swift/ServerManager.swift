import SwiftUI
import AppKit

struct ServerManager: View {
    @ObservedObject var model: ProxyModel
    @State private var editing: ProxyServer?
    @State private var formOpen = false
    @State private var deleting: ProxyServer?
    @State private var name = ""
    @State private var link = ""
    @State private var message: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if formOpen {
                Text(editing == nil ? "Добавить сервер" : "Изменить сервер").font(.headline)
                TextField("Название сервера", text: $name).textFieldStyle(.roundedBorder)
                if !model.serverInUse(editing?.id) {
                    HStack {
                        SecureField(editing == nil ? "Ссылка vless://" : "Новая ссылка vless://", text: $link)
                            .accessibilityLabel("Ссылка VLESS")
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
                            try model.saveServer(id: editing?.id, name: name, link: link)
                            closeForm()
                        }
                    }.keyboardShortcut(.defaultAction).disabled(model.busy)
                }
                Spacer()
            } else {
                if model.servers.isEmpty {
                    ManagementEmptyState(title: "Нет серверов", symbol: "network", actionTitle: "Добавить сервер…") {
                        edit(nil)
                    }.disabled(model.busy)
                } else {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 0) {
                            ForEach(model.servers) { server in
                                let selected = model.cascade.enabled ? model.activeReserveID == server.id : server.id == model.selectedServer?.id
                                ManagementRow(name: server.name, selected: selected) {
                                    Button { edit(server) } label: { Image(systemName: "square.and.pencil").frame(width: 24, height: 24) }
                                        .buttonStyle(.borderless).help("Редактировать сервер")
                                        .accessibilityLabel("Редактировать сервер \(server.name)")
                                    Menu {
                                        Button("Использовать") { model.choose(server) }.disabled(selected || model.cascade.enabled)
                                        Button("Удалить…", role: .destructive) {
                                            if selected && model.state.enabled && !model.cascade.enabled {
                                                message = "Сначала выберите другой сервер или выключите V2DPI"
                                            } else { deleting = server }
                                        }
                                    } label: { Image(systemName: "ellipsis").frame(width: 24, height: 24) }
                                    .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                                    .accessibilityLabel("Действия с сервером \(server.name)")
                                }
                            }
                        }
                    }.disabled(model.busy)
                }
            }
            if let info = message ?? model.state.error ?? model.notice {
                Text(info).font(.caption).foregroundStyle(.secondary)
            }
        }
        .padding(12).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(ManagementToolbar(label: "Добавить сервер", isEnabled: !model.busy && !formOpen) { edit(nil) })
        .alert("Удалить сервер из V2DPI?", isPresented: Binding(get: { deleting != nil },
            set: { if !$0 { deleting = nil } }), presenting: deleting) { server in
            Button("Удалить", role: .destructive) { perform { try model.removeServer(server.id) } }
            Button("Отмена", role: .cancel) {}
        } message: { server in Text(server.name) }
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

    private func perform(_ action: () throws -> Void) {
        message = nil
        do { try action() } catch { message = error.localizedDescription }
    }
}

struct ReserveManager: View {
    @ObservedObject var model: ProxyModel
    @State private var draft = ServerCascade()
    @State private var saved = false

    private var available: [ProxyServer] {
        model.servers.filter { !draft.serverIDs.contains($0.id) }
    }
    private var ready: Bool {
        !draft.enabled || ((2...3).contains(draft.serverIDs.count) && (try? draft.members(in: model.servers)) != nil)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Text("Автоматически выбирать доступный сервер").font(.headline)
                Spacer()
                Toggle("Автоматически выбирать доступный сервер", isOn: $draft.enabled)
                    .labelsHidden().toggleStyle(.switch)
            }
            Text("Первый доступный сервер принимает новые соединения. После минуты стабильной работы приоритетный сервер снова становится активным.")
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    Text("Порядок серверов").font(.subheadline.weight(.semibold))
                    Spacer()
                    Menu("Добавить сервер") {
                        ForEach(available) { server in
                            Button(server.name) { draft.serverIDs.append(server.id) }
                        }
                    }.fixedSize().disabled(available.isEmpty || draft.serverIDs.count >= 3)
                }
                VStack(spacing: 0) {
                    if draft.serverIDs.isEmpty {
                        Text(model.servers.count < 2 ? "Добавьте хотя бы два VLESS-сервера в разделе «Управление серверами»." : "Выберите основной сервер, затем добавьте резервный.")
                            .foregroundStyle(.secondary).multilineTextAlignment(.center)
                            .frame(maxWidth: .infinity).padding(14)
                    } else {
                        ForEach(Array(draft.serverIDs.enumerated()), id: \.element) { index, id in
                            HStack(spacing: 10) {
                                Text("\(index + 1)").monospacedDigit().foregroundStyle(.secondary).frame(width: 16)
                                Text(model.servers.first { $0.id == id }?.name ?? "Сервер удалён")
                                    .fontWeight(index == 0 ? .medium : .regular).lineLimit(1)
                                Spacer()
                                icon("chevron.up", "Повысить приоритет", index == 0) { draft.serverIDs.swapAt(index, index - 1) }
                                icon("chevron.down", "Понизить приоритет", index + 1 == draft.serverIDs.count) { draft.serverIDs.swapAt(index, index + 1) }
                                icon("minus.circle", "Убрать из списка", false) { draft.serverIDs.remove(at: index) }
                            }.padding(.horizontal, 10).frame(height: 32)
                            if index + 1 < draft.serverIDs.count { Divider() }
                        }
                    }
                }
                .background(.quaternary.opacity(0.55), in: RoundedRectangle(cornerRadius: 8))
            }
            Spacer(minLength: 0)
            HStack {
                if let error = model.state.error { Text(error).font(.caption).foregroundStyle(.secondary).textSelection(.enabled) }
                else if model.cascade.enabled { Text(model.reserveStatus).font(.caption).foregroundStyle(.secondary) }
                else if saved { Text("Сохранено").font(.caption).foregroundStyle(.secondary) }
                Spacer()
                Button("Сохранить") {
                    Task { await model.configureCascade(draft); saved = model.state.error == nil }
                }.keyboardShortcut(.defaultAction).disabled(draft == model.cascade || !ready)
            }
        }
        .padding(18).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .disabled(model.busy)
        .onAppear { draft = model.cascade }
        .onChange(of: draft) { _, _ in saved = false }
    }

    private func icon(_ symbol: String, _ label: String, _ disabled: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) { Image(systemName: symbol).frame(width: 20, height: 24) }
            .buttonStyle(.borderless).help(label).accessibilityLabel(label).disabled(disabled)
    }
}
