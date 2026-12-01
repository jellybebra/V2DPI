import Foundation

struct ProxyServer: Identifiable, Codable, Sendable {
    let id: String
    var name: String
    let outbound: Data

    var identity: String? {
        outbound.withUnsafeBytes { bytes in
            guard let text = v2dpi_outbound_identity(bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count) else { return nil }
            defer { v2dpi_free_string(text) }
            return String(cString: text)
        }
    }

    static func fromLink(_ text: String, name: String = "", id: String = UUID().uuidString) throws -> ProxyServer {
        var link = text
        let parsed = link.withUTF8 { v2dpi_parse_link($0.baseAddress, $0.count) }
        defer {
            v2dpi_free_string(parsed.outbound)
            v2dpi_free_string(parsed.name)
            v2dpi_free_string(parsed.error)
        }
        guard let outbound = parsed.outbound, let label = parsed.name else {
            throw ProxyError(parsed.error.map { String(cString: $0) } ?? "Некорректная ссылка VLESS")
        }
        let title = name.trimmingCharacters(in: .whitespacesAndNewlines)
        return ProxyServer(id: id, name: title.isEmpty ? String(cString: label) : title,
                           outbound: Data(bytes: outbound, count: strlen(outbound)))
    }
}
