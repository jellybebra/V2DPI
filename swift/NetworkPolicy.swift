import Foundation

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
