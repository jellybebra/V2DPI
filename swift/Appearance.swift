import SwiftUI

// Neutral shadcn surfaces match the shared management window and follow macOS appearance.
struct InterfacePalette {
    let surface, ink, selection, canvas: Color
    var accent: Color { ink }

    private static func gray(_ byte: Double) -> Color {
        Color(.sRGB, white: byte / 255, opacity: 1)
    }
    static let light = Self(surface: gray(255), ink: gray(10), selection: gray(245), canvas: gray(250))
    static let dark = Self(surface: gray(10), ink: gray(250), selection: gray(38), canvas: gray(23))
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
    @Environment(\.colorScheme) private var scheme
    @ViewBuilder var content: () -> Content

    var body: some View {
        let colors: InterfacePalette = scheme == .dark ? .dark : .light
        content().environment(\.interfacePalette, colors).tint(colors.accent)
            .foregroundStyle(colors.ink).background(colors.surface)
    }
}
