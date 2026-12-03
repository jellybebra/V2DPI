import SwiftUI
import AppKit

private struct ManagementSizeKey: EnvironmentKey {
    static let defaultValue = CGSize(width: 920, height: 716)
}

extension EnvironmentValues {
    var managementSize: CGSize {
        get { self[ManagementSizeKey.self] }
        set { self[ManagementSizeKey.self] = newValue }
    }
}

extension View {
    func catalogList() -> some View {
        // macOS adds a gutter on both sides of a plain List, outside the row insets.
        listStyle(.plain).scrollContentBackground(.hidden).padding(.horizontal, -8)
    }

    func catalogRow(nested: Bool = false) -> some View {
        padding(.leading, nested ? 30 : 0)
            .frame(maxWidth: .infinity, alignment: .leading)
            .overlay(alignment: .leading) {
                if nested {
                    Rectangle().fill(.primary.opacity(0.13)).frame(width: 1)
                        .padding(.leading, 14.5).allowsHitTesting(false).accessibilityHidden(true)
                }
            }
            .listRowInsets(EdgeInsets()).listRowSeparator(.hidden).listRowBackground(Color.clear)
    }
}

struct ServerGroupHeader<Actions: View>: View {
    @Environment(\.interfacePalette) private var palette
    let title: String
    let expanded: Bool
    let toggle: () -> Void
    @ViewBuilder var actions: () -> Actions

    var body: some View {
        HStack(spacing: 4) {
            Button(action: toggle) {
                HStack(spacing: 8) {
                    Image(systemName: expanded ? "chevron.down" : "chevron.right")
                        .font(.system(size: 10, weight: .semibold)).foregroundStyle(.secondary)
                        .frame(width: 14)
                    Text(title).font(.system(size: 13, weight: .semibold)).lineLimit(1)
                    Spacer(minLength: 0)
                }.frame(maxHeight: .infinity).contentShape(Rectangle())
            }.buttonStyle(.plain).accessibilityLabel(title)
                .accessibilityValue(expanded ? "Развёрнуто" : "Свёрнуто")
            actions().labelStyle(.iconOnly).buttonStyle(.borderless)
        }
        .padding(.horizontal, 8).frame(height: 36)
        .background(palette.selection, in: RoundedRectangle(cornerRadius: 6))
        .padding(.top, 6)
    }
}

struct ManagementEmptyState: View {
    let title: String
    let symbol: String
    let actionTitle: String
    let action: () -> Void

    var body: some View {
        VStack(spacing: 12) {
            Image(systemName: symbol)
                .font(.system(size: 34, weight: .regular))
                .foregroundStyle(.secondary)
                .accessibilityHidden(true)
            Text(title).font(.title3.weight(.semibold))
            Button(actionTitle, action: action)
        }
        .multilineTextAlignment(.center)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

struct ManagementRow<Actions: View>: View {
    @Environment(\.colorScheme) private var colorScheme
    let name: String
    let selected: Bool
    var detail: String? = nil
    var isServer = false
    var select: (() -> Void)? = nil
    @ViewBuilder var actions: () -> Actions

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: isServer ? 8 : 10) {
                Image(systemName: isServer ? "server.rack" : "square.stack.3d.up")
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(.secondary)
                    .frame(width: 30, height: 30)
                    .background(Color.secondary.opacity(0.10),
                                in: RoundedRectangle(cornerRadius: 8))
                    .accessibilityHidden(true)
                if let select {
                    Button(action: select) { rowLabel.contentShape(Rectangle()) }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Выбрать " + name)
                } else {
                    rowLabel
                }
                HStack(spacing: 6) { actions() }
                    .font(.system(size: 14)).foregroundStyle(.secondary)
            }
            .padding(.vertical, 8)
            .frame(minHeight: 44)
            .padding(.vertical, isServer ? 0 : 2)
            Divider().padding(.leading, isServer ? 38 : 40)
        }
        .background(selected ? Color(.sRGB, white: (colorScheme == .dark ? 24 : 173) / 255, opacity: 1) : Color.clear)
    }

    private var rowLabel: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(name).font(.system(size: 13, weight: .medium)).lineLimit(detail == nil ? 2 : 1)
            if let detail { Text(detail).font(.system(size: 11, design: .monospaced)).foregroundStyle(.secondary).lineLimit(1) }
        }.frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityValue(selected ? "Выбран" : "")
    }

}
