import SwiftUI
import AppKit

enum AppTheme: String, CaseIterable {
    case system, light, dark
    static let key = "appearanceTheme"

    var title: String {
        switch self {
        case .system: return "Системная"
        case .light: return "Светлая"
        case .dark: return "Тёмная"
        }
    }

    var appearance: NSAppearance? {
        switch self {
        case .system: return nil
        case .light: return NSAppearance(named: .aqua)
        case .dark: return NSAppearance(named: .darkAqua)
        }
    }
}

private struct RGB: Decodable {
    let red, green, blue: Double

    init(_ rgb: UInt32) {
        red = Double((rgb >> 16) & 255) / 255
        green = Double((rgb >> 8) & 255) / 255
        blue = Double(rgb & 255) / 255
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        let hex = try container.decode(String.self)
        guard hex.count == 7, hex.first == "#", let rgb = UInt32(hex.dropFirst(), radix: 16) else {
            throw DecodingError.dataCorruptedError(in: container, debugDescription: "Invalid palette color")
        }
        self.init(rgb)
    }

    func mixed(with other: RGB, by amount: Double) -> Color {
        Color(.sRGB, red: red + (other.red - red) * amount,
              green: green + (other.green - green) * amount,
              blue: blue + (other.blue - blue) * amount)
    }
    var color: Color { Color(.sRGB, red: red, green: green, blue: blue) }
}

struct InterfacePalette: Decodable {
    private let base, text, highlight: RGB
    private enum CodingKeys: String, CodingKey {
        case base = "surface", text = "ink", highlight = "accent"
    }
    var surface: Color { base.color }
    var ink: Color { text.color }
    var accent: Color { highlight.color }
    var selection: Color { base.mixed(with: text, by: 0.09) }
    var canvas: Color { base.mixed(with: text, by: 0.025) }

    static let light = Self(base: RGB(0xffffff), text: RGB(0x1a1c1f), highlight: RGB(0x339cff))
    static let dark = Self(base: RGB(0x181818), text: RGB(0xffffff), highlight: RGB(0x339cff))
}

struct InterfacePreset: Decodable, Identifiable {
    let id, name: String
    let light, dark: InterfacePalette?

    func colors(for scheme: ColorScheme) -> InterfacePalette? { scheme == .dark ? dark : light }

    static let all: [Self] = {
        guard let url = Bundle.main.url(forResource: "interface-palettes", withExtension: "json"),
              let data = try? Data(contentsOf: url),
              let presets = try? JSONDecoder().decode([Self].self, from: data) else {
            return [Self(id: "codex", name: "Codex", light: .light, dark: .dark)]
        }
        return presets
    }()
}

private struct PaletteKey: EnvironmentKey {
    static let defaultValue = InterfacePalette.light
}

extension EnvironmentValues {
    var interfacePalette: InterfacePalette {
        get { self[PaletteKey.self] }
        set { self[PaletteKey.self] = newValue }
    }
}

struct ThemedContent<Content: View>: View {
    weak var window: NSWindow?
    @AppStorage(AppTheme.key) private var theme = AppTheme.system
    @Environment(\.colorScheme) private var scheme
    @AppStorage("lightPreset") private var light = "codex"
    @AppStorage("darkPreset") private var dark = "codex"
    @ViewBuilder var content: () -> Content

    var body: some View {
        let id = scheme == .dark ? dark : light
        let colors = InterfacePreset.all.first { $0.id == id }?.colors(for: scheme)
            ?? (scheme == .dark ? InterfacePalette.dark : .light)
        content().environment(\.interfacePalette, colors).tint(colors.accent)
            .foregroundStyle(colors.ink).background(colors.surface)
            .onChange(of: theme, initial: true) { _, choice in window?.appearance = choice.appearance }
    }
}

private struct PaletteSample: View {
    let colors: InterfacePalette
    let size: CGFloat

    var body: some View {
        Text(verbatim: "Aa")
            .font(.system(size: size * 0.49, weight: .semibold))
            .foregroundStyle(colors.accent)
            .frame(width: size, height: size)
            .background(colors.surface, in: Circle())
            .overlay(Circle().strokeBorder(colors.ink.opacity(0.18), lineWidth: 1))
            .accessibilityHidden(true)
    }
}

struct PalettePicker: View {
    @Binding var selection: String
    @Environment(\.colorScheme) private var scheme
    @Environment(\.interfacePalette) private var palette
    @State private var expanded = false
    @State private var hovered: String?
    @FocusState private var focused: String?

    private var choices: [InterfacePreset] {
        let available = InterfacePreset.all.filter { $0.colors(for: scheme) != nil }
        return available.filter { $0.id != "codex" } + available.filter { $0.id == "codex" }
    }

    var body: some View {
        let current = choices.first { $0.id == selection } ?? InterfacePreset.all[0]
        Button { expanded.toggle() } label: {
            HStack(spacing: 8) {
                PaletteSample(colors: current.colors(for: scheme) ?? palette, size: 21)
                Text(current.name).lineLimit(1)
                Spacer(minLength: 4)
                Image(systemName: "chevron.down").font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(.secondary)
            }
            .padding(.horizontal, 8).frame(width: 156, height: 30)
            .background(palette.selection, in: RoundedRectangle(cornerRadius: 7))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Палитра").accessibilityValue(current.name)
        .popover(isPresented: $expanded, arrowEdge: .bottom) {
            ScrollViewReader { reader in
                ScrollView {
                    VStack(spacing: 0) {
                        ForEach(choices) { preset in
                            Button {
                                selection = preset.id
                                expanded = false
                            } label: {
                                HStack(spacing: 9) {
                                    PaletteSample(colors: preset.colors(for: scheme) ?? palette, size: 24)
                                    Text(preset.name).font(.system(size: 13, weight: .medium))
                                    Spacer()
                                    if preset.id == current.id {
                                        Image(systemName: "checkmark").font(.system(size: 11, weight: .semibold))
                                    }
                                }
                                .padding(.horizontal, 8).frame(height: 34)
                                .background(hovered == preset.id || focused == preset.id ? palette.selection : Color.clear,
                                            in: RoundedRectangle(cornerRadius: 6))
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain).focused($focused, equals: preset.id)
                            .onHover { inside in
                                if inside { hovered = preset.id } else if hovered == preset.id { hovered = nil }
                            }
                            .accessibilityLabel(preset.name)
                            .accessibilityAddTraits(preset.id == current.id ? .isSelected : [])
                            .id(preset.id)
                        }
                    }.padding(5)
                }
                .onMoveCommand { direction in
                    guard direction == .up || direction == .down else { return }
                    let options = choices
                    let index = options.firstIndex { $0.id == focused } ?? (direction == .down ? -1 : options.count)
                    let next = options[min(max(0, index + (direction == .down ? 1 : -1)), options.count - 1)].id
                    focused = next
                    reader.scrollTo(next)
                }
                .onExitCommand { expanded = false }
            }
            .frame(width: 232, height: min(320, CGFloat(choices.count * 34 + 10)))
            .foregroundStyle(palette.ink).background(palette.canvas)
            .onDisappear { hovered = nil }
        }
    }
}
