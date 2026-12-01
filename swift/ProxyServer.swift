import Foundation

struct ProxyServer: Identifiable, Codable, Equatable, Sendable {
    let id: String
    var name: String
    let outbound: Data
    var subscription: String?

    // A shared endpoint keeps one ID for selection, probes and priority.
    // Other feeds can give that same endpoint their own display name.
    var otherSubscriptionNames: [String: String]?

    func removingSource(_ source: String?) -> ProxyServer? {
        var kept = self
        if source == subscription {
            guard let next = otherSubscriptionNames?.keys.min(),
                  let title = otherSubscriptionNames?[next] else { return nil }
            kept.subscription = next
            kept.name = title
            kept.otherSubscriptionNames?.removeValue(forKey: next)
        } else if let source {
            kept.otherSubscriptionNames?.removeValue(forKey: source)
        }
        if kept.otherSubscriptionNames?.isEmpty == true { kept.otherSubscriptionNames = nil }
        return kept
    }

    var endpointLabel: String? {
        guard let config = (try? JSONSerialization.jsonObject(with: outbound)) as? [String: Any],
              let settings = config["settings"] as? [String: Any] else { return nil }
        let peer = (settings["vnext"] as? [[String: Any]])?.first ?? settings
        guard let host = peer["address"] as? String, let port = peer["port"] as? Int else { return nil }
        return host.contains(":") ? "[\(host)]:\(port)" : "\(host):\(port)"
    }

    var identity: String? {
        outbound.withUnsafeBytes { bytes in
            guard let text = v2dpi_outbound_identity(bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count) else { return nil }
            defer { v2dpi_free_string(text) }
            return String(cString: text)
        }
    }

    static func downloadSubscription(_ url: URL) async throws -> [ProxyServer] {
        let config = URLSessionConfiguration.ephemeral
        config.timeoutIntervalForResource = 25
        let session = URLSession(configuration: config)
        defer { session.invalidateAndCancel() }
        var data = Data()
        let limit = 4 * 1024 * 1024
        do {
            let (bytes, response) = try await session.bytes(from: url)
            guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode) else {
                throw ProxyError("Не удалось загрузить подписку")
            }
            guard response.expectedContentLength <= limit else { throw ProxyError("Подписка больше 4 МиБ") }
            for try await byte in bytes {
                guard data.count < limit else { throw ProxyError("Подписка больше 4 МиБ") }
                data.append(byte)
            }
        } catch let error as ProxyError { throw error }
        catch { throw ProxyError("Не удалось загрузить подписку. Проверьте ссылку и подключение") }
        struct Parsed: Decodable { let links: [String]?; let error: String? }
        let parsed: Parsed = try data.withUnsafeBytes { bytes in
            guard let text = v2dpi_subscription_links(bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count) else {
                throw ProxyError("Подписка пуста")
            }
            defer { v2dpi_free_string(text) }
            return try JSONDecoder().decode(Parsed.self, from: Data(bytes: text, count: strlen(text)))
        }
        guard let links = parsed.links else { throw ProxyError(parsed.error ?? "Не удалось прочитать подписку") }
        return try links.map { try fromLink($0) }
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
