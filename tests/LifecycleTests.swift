import Foundation
import Darwin

actor ProbeFixture {
    private(set) var calls = 0
    private(set) var retryOptions: [Bool] = []
    private var pending: [Int: CheckedContinuation<Int, Error>] = [:]

    func measure(_ server: ProxyServer, fastRetry: Bool) async throws -> Int {
        retryOptions.append(fastRetry)
        calls += 1
        let call = calls
        return try await withCheckedThrowingContinuation { pending[call] = $0 }
    }

    func finish(_ call: Int, _ result: Result<Int, Error>) {
        pending.removeValue(forKey: call)!.resume(with: result)
    }
}

// Real Unix sockets with scripted replies: never connects to the installed helper.
final class FakeHelper: @unchecked Sendable {
    let path = "/tmp/zapret-test-\(UUID().uuidString).sock"
    private let listener: Int32
    private let lock = NSLock()
    private var history: [String] = []
    private let done = DispatchSemaphore(value: 0)
    var commands: [String] { lock.withLock { history } }

    init(reply: @escaping (String, [String: Any], Int32) -> Bool) throws {
        listener = socket(AF_UNIX, SOCK_STREAM, 0)
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let bytes = Array(path.utf8CString)
        withUnsafeMutableBytes(of: &address.sun_path) { destination in
            bytes.withUnsafeBytes { destination.copyBytes(from: $0) }
        }
        let result = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.bind(listener, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        precondition(result == 0 && listen(listener, 1) == 0)
        DispatchQueue.global().async { [self] in
            defer { done.signal() }
            let fd = accept(listener, nil, nil)
            guard fd >= 0 else { return }
            defer { Darwin.close(fd) }
            var noSignal: Int32 = 1
            setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &noSignal, socklen_t(MemoryLayout<Int32>.size))
            var pending = Data()
            var buffer = [UInt8](repeating: 0, count: 1024)
            while true {
                let count = Darwin.read(fd, &buffer, buffer.count)
                if count <= 0 { return }
                pending.append(contentsOf: buffer.prefix(count))
                while let end = pending.firstIndex(of: 10) {
                    let request = try! JSONSerialization.jsonObject(with: pending.prefix(upTo: end)) as! [String: Any]
                    pending.removeSubrange(...end)
                    let command = request["command"] as! String
                    lock.withLock { history.append(command) }
                    if !reply(command, request, fd) { return }
                }
            }
        }
    }

    func finish() {
        precondition(done.wait(timeout: .now() + 5) == .success, "Fake helper did not see EOF")
        Darwin.close(listener)
        unlink(path)
    }

    static func send(_ fd: Int32, running: Bool = false, ok: Bool = true, port: Int = 49946, policy: [String: Any]? = nil, networkKey: String? = nil, youtubeExclusions: [String:Int]? = nil, youtubeStatus: [String:Any]? = nil, version: String = "development-helper") {
        var value: [String: Any] = ["ok": ok, "running": running, "port": port,
            "version": version, "protocolVersion": 32, "error": ok ? NSNull() : "Network changed" as Any]
        if let youtubeStatus { value["youtubeStatus"] = youtubeStatus }
        if let youtubeExclusions { value["youtubeExclusions"] = youtubeExclusions }
        if let policy { value["policy"] = policy }
        if let networkKey { value["networkKey"] = networkKey; value["networkInterface"] = "en0" }
        var data = try! JSONSerialization.data(withJSONObject: value)
        data.append(10)
        data.withUnsafeBytes { bytes in
            var offset = 0
            while offset < bytes.count {
                let count = Darwin.write(fd, bytes.baseAddress!.advanced(by: offset), bytes.count - offset)
                if count <= 0 { return }
                offset += count
            }
        }
    }
}

@main
struct LifecycleTests {
    static func bundledDocument(_ id: String) throws -> EditableProfileConfiguration {
        let url = Bundle.main.executableURL!.deletingLastPathComponent().appendingPathComponent("catalog.json")
        let catalog = try JSONDecoder().decode(RecommendedCatalog.self, from: Data(contentsOf: url))
        guard let entry = catalog.profiles.first(where: { $0.id == id }) else {
            throw ProxyError("Missing catalog fixture: \(id)")
        }
        return entry.document
    }

    @MainActor
    static func checkServerProbes() async throws {
        let fixture = ProbeFixture()
        let probes = ServerProbes { try await fixture.measure($0, fastRetry: $1) }
        let first = ProxyServer(id: "one", name: "One", outbound: Data("first".utf8))
        let second = ProxyServer(id: "two", name: "Two", outbound: Data("second".utf8))
        func waitFor(_ condition: () async -> Bool) async throws {
            let deadline = ContinuousClock.now.advanced(by: .seconds(3))
            while !(await condition()) {
                precondition(ContinuousClock.now < deadline, "Probe test timed out")
                try await Task.sleep(nanoseconds: 5_000_000)
            }
        }

        let (starts, entered) = AsyncStream<Void>.makeStream()
        var startEvents = starts.makeAsyncIterator()
        let release = DispatchSemaphore(value: 0)
        let slots = DispatchSemaphore(value: 4)
        let batch = (0..<7).map { index in
            Task {
                try await ServerProbeQueue.run { _ in
                    precondition(slots.wait(timeout: .now()) == .success, "More than four simultaneous probes")
                    defer { slots.signal() }
                    entered.yield(())
                    precondition(release.wait(timeout: .now() + 5) == .success, "Probe queue stalled")
                    return index
                }
            }
        }
        for _ in 0..<4 { _ = await startEvents.next() }
        let cancelled = Task {
            try await ServerProbeQueue.run { _ in preconditionFailure("Launched a cancelled queued probe") }
        }
        cancelled.cancel()
        release.signal()
        _ = await startEvents.next()
        for _ in 1..<batch.count { release.signal() }
        for (index, task) in batch.enumerated() {
            let result = try await task.value
            precondition(result == index)
        }
        entered.finish()
        do { _ = try await cancelled.value; preconditionFailure("Expected cancellation") }
        catch is CancellationError {}
        print("PASS: four concurrent blocking probes, rolling queue and queued cancellation")

        probes.check(first)
        probes.check(first)
        probes.checkAll([first, second])
        precondition(probes.results[first.id] == .checking && probes.results[second.id] == .checking)
        try await waitFor { await fixture.calls == 2 }
        await fixture.finish(1, .success(42))
        await fixture.finish(2, .failure(ProxyError("Unavailable")))
        try await waitFor { !probes.isChecking }
        precondition(probes.results.values.contains(.success(42)))
        precondition(probes.results.values.contains(.failure("Unavailable")))

        probes.setFastRetry(true)
        precondition(probes.results.isEmpty, "Changing the option must invalidate old measurements")
        probes.check(first)
        try await waitFor { await fixture.calls == 3 }
        let options = await fixture.retryOptions
        precondition(options == [false, false, true], "Checks must use the selected retry option")
        let changed = ProxyServer(id: first.id, name: first.name, outbound: Data("changed".utf8))
        probes.reconcile([changed, second])
        precondition(probes.results[first.id] == nil)
        probes.check(changed)
        try await waitFor { await fixture.calls == 4 }
        await fixture.finish(3, .success(999))
        await fixture.finish(4, .success(24))
        try await waitFor { !probes.isChecking }
        precondition(probes.results[first.id] == .success(24), "Stale profile result replaced the new check")
        probes.reconcile([second])
        precondition(probes.results[first.id] == nil)

        probes.check(second)
        try await waitFor { await fixture.calls == 5 }
        let closing = Task { await probes.shutdown() }
        try await waitFor { !probes.isChecking }
        await fixture.finish(5, .success(88))
        await closing.value
        precondition(probes.results[second.id] == nil, "Cancelled probe published a result")
        print("PASS: per-server checks, deduplication, partial failure, profile invalidation and shutdown")
    }

    static func checkServerLibrary() throws {
        let temp = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: temp, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: temp) }
        // An unrelated client's configs alongside a fresh install must not become servers.
        let clean = temp.appendingPathComponent("Zapret Local")
        let neighbor = temp.appendingPathComponent("v2rayN/binConfigs")
        try FileManager.default.createDirectory(at: neighbor, withIntermediateDirectories: true)
        try Data(#"{"outbounds":[{"tag":"proxy","protocol":"vless"}]}"#.utf8).write(to: neighbor.appendingPathComponent("config.json"))
        let fresh = try ServerStore(directory: clean).read()
        precondition(fresh.servers.isEmpty && fresh.selectedID == nil)
        let store = ServerStore(directory: temp)
        let uri = "vless://11111111-1111-4111-8111-111111111111@vpn.example.com:443?security=tls&type=tcp&sni=example.com&alpn=h2%2Chttp%2F1.1#Office%20TLS"
        let first = try ProxyServer.fromLink(uri, id: "one")
        precondition(first.name == "Office TLS")
        let alias = try ProxyServer.fromLink(uri.replacingOccurrences(of: "sni=example.com", with: "sni=EXAMPLE.COM"),
                                             name: "Мой сервер", id: "selected-alias")
        precondition(first.identity != nil && first.identity == alias.identity)
        let reserve = try ProxyServer.fromLink(uri.replacingOccurrences(of: "vpn.example.com", with: "reserve.example.com"), id: "reserve")
        let savedRoute = ServerLibrary(servers: [first, reserve], cascade: ServerCascade(enabled: true), selectedID: first.id)
        var old = try JSONSerialization.jsonObject(with: JSONEncoder().encode(savedRoute)) as! [String: Any]
        old["cascade"] = ["enabled": true, "serverIDs": [reserve.id, first.id]]
        var roundTrip = try JSONDecoder().decode(ServerLibrary.self, from: JSONSerialization.data(withJSONObject: old))
        let initialRoute = try JSONSerialization.jsonObject(with: roundTrip.connectionData()) as! [String: [NSDictionary]]
        let firstNode = try JSONSerialization.jsonObject(with: first.outbound) as! NSDictionary
        precondition(initialRoute["priority"]?.last == firstNode)
        try roundTrip.setPriority([first.id, reserve.id])
        roundTrip.servers.swapAt(0, 1)
        let payload = try JSONSerialization.jsonObject(with: roundTrip.connectionData()) as! [String: Any]
        let nodes = payload["priority"] as! [NSDictionary]
        let expected = try [first, reserve].map { try JSONSerialization.jsonObject(with: $0.outbound) as! NSDictionary }
        precondition(nodes == expected)
        try roundTrip.remove(reserve.id, enabled: true)
        let single = try roundTrip.connectionData()
        precondition(single == first.outbound && roundTrip.cascade?.enabled == false)
        let source = "https://example.com/subscription"
        var subscription = ServerLibrary(servers: [first], selectedID: first.id)
        try subscription.replaceSubscription(source, nodes: [alias, reserve, reserve], connected: false)
        precondition(subscription.servers.map(\.id) == [first.id, reserve.id])
        precondition(subscription.servers.map(\.subscription) == [nil, source])
        precondition(subscription.servers[0].name == first.name)
        precondition(subscription.servers[0].otherSubscriptionNames == [source: alias.name])

        // Both feed entries already exist as manual servers, including the active one.
        var overlap = savedRoute
        try overlap.replaceSubscription(source, nodes: [alias, reserve], connected: true)
        let reloaded = try JSONDecoder().decode(ServerLibrary.self, from: JSONEncoder().encode(overlap))
        let route = try reloaded.connectionData()
        let reloadedRoute = try JSONSerialization.jsonObject(with: route) as! NSDictionary
        let originalRoute = try JSONSerialization.jsonObject(with: savedRoute.connectionData()) as! NSDictionary
        precondition(reloadedRoute == originalRoute)
        precondition(reloaded.servers.map(\.id) == [first.id, reserve.id])
        precondition(reloaded.servers.allSatisfy { $0.subscription == nil && $0.otherSubscriptionNames?[source] != nil })
        try overlap.replaceSubscription(source, nodes: [alias, reserve], connected: true)
        precondition(overlap == reloaded)
        try overlap.replaceSubscription(source, nodes: [reserve], connected: true)
        precondition(overlap.selected == first)
        precondition(overlap.servers[1].otherSubscriptionNames == [source: reserve.name])
        try overlap.remove(reserve.id, source: source, enabled: true)
        precondition(overlap == savedRoute)

        let otherFeed = "https://example.com/other"
        var shared = ServerLibrary()
        try shared.replaceSubscription(source, nodes: [first], connected: false)
        try shared.replaceSubscription(otherFeed, nodes: [alias], connected: true)
        try shared.replaceSubscription(source, nodes: [reserve], connected: true)
        precondition(shared.selectedID == first.id && shared.selected?.subscription == otherFeed)
        precondition(shared.selected?.name == alias.name && shared.selected?.otherSubscriptionNames == nil)
        try subscription.setPriority([reserve.id, first.id])
        let refreshed = ProxyServer(id: "new-id", name: "Renamed", outbound: reserve.outbound)
        try subscription.replaceSubscription(source, nodes: [refreshed], connected: false)
        precondition(subscription.priorityServers.map(\.id) == [reserve.id, first.id])
        precondition(subscription.servers.last?.name == "Renamed")
        subscription.selectedID = reserve.id
        let beforeRefresh = subscription
        do {
            try subscription.replaceSubscription(source, nodes: [alias], connected: true)
            fatalError("Refresh removed the active manual selection")
        } catch is ProxyError {}
        precondition(subscription == beforeRefresh)
        let legacy = ServerLibrary(servers: [first, alias], selectedID: alias.id)
        let catalog = clean.appendingPathComponent("servers.json")
        try JSONEncoder().encode(legacy).write(to: catalog)
        let previous = ServerStore(directory: clean)
        let merged = try previous.read()
        precondition(merged.servers.count == 1 && merged.selected?.name == alias.name && merged.selectedID == alias.id)
        try previous.change { try $0.put(alias) }
        let persisted = try JSONDecoder().decode(ServerLibrary.self, from: Data(contentsOf: catalog))
        precondition(persisted.servers.count == 1 && persisted.selectedID == alias.id)
        // Old versions could keep only an outbound without a selected-server.json.
        try first.outbound.write(to: temp.appendingPathComponent("vless.json"))
        let migrated = try store.read()
        precondition(first.identity != nil && migrated.selected?.identity == first.identity)
        let current = migrated.selected!
        let second = try ProxyServer.fromLink(uri.replacingOccurrences(of: "vpn.example", with: "other.example"), id: "two")
        try store.change { try $0.put(second) }
        do {
            try store.change { try $0.put(first) }
            fatalError("Duplicate accepted")
        } catch is ProxyError {}
        do {
            try store.change { try $0.remove(current.id, enabled: true) }
            fatalError("Removed active server")
        } catch is ProxyError {}
        let afterFailure = try store.read()
        precondition(afterFailure.selectedID == current.id && afterFailure.servers.count == 2)
        try store.change { try $0.put(second, select: true) }
        try store.change { try $0.remove(current.id, enabled: true) }
        var renamed = second
        renamed.name = "Renamed"
        try store.change { try $0.put(renamed) }
        let reopened = try store.read()
        precondition(reopened.selected?.name == "Renamed" && reopened.servers.count == 1)
        try store.change { try $0.remove(second.id, enabled: false) }
        let empty = try store.read()
        precondition(empty.servers.isEmpty && empty.selected == nil)
        let permissions = try FileManager.default.attributesOfItem(atPath: temp.appendingPathComponent("servers.json").path)
        precondition((permissions[.posixPermissions] as? NSNumber)?.intValue == 0o600)
        let key = Data(repeating: 42, count: 32).base64EncodedString().replacingOccurrences(of: "=", with: "")
        let reality = uri.replacingOccurrences(of: "security=tls", with: "security=reality")
            .replacingOccurrences(of: "alpn=h2%2Chttp%2F1.1", with: "pbk=" + key + "&sid=aabb&spx=%2Fhello")
        let node = try ProxyServer.fromLink(reality)
        for hint in ["true", "false"] {
            let link = reality.replacingOccurrences(of: "type=tcp", with: "type=tcp&support-x25519mlkem768=" + hint)
            let imported = try ProxyServer.fromLink(link)
            precondition(imported.name == node.name && imported.identity == node.identity)
        }
        let json = try JSONSerialization.jsonObject(with: node.outbound) as! [String:Any]
        let tls = (json["streamSettings"] as! [String:Any])["realitySettings"] as! [String:Any]
        precondition(tls["spiderX"] as? String == "/hello" && tls["publicKey"] as? String == key)
        for bad in [uri.replacingOccurrences(of: "tcp", with: "ws"), uri.replacingOccurrences(of: "443", with: "99999"),
                    uri.replacingOccurrences(of: "type=tcp", with: "type=tcp&allowInsecure=1"),
                    reality.replacingOccurrences(of: "type=tcp", with: "type=tcp&support-x25519mlkem768=oops"),
                    reality.replacingOccurrences(of: "type=tcp", with: "type=tcp&support-x25519mlkem768=true&support-x25519mlkem768=false"),
                    reality.replacingOccurrences(of: key, with: "bad")] {
            do { _ = try ProxyServer.fromLink(bad); fatalError("Invalid link accepted") }
            catch is ProxyError {}
        }
        print("PASS: independent server catalog, migration, TLS/REALITY links, active deletion and persistence")
    }

    static func checkFirstConnectionWithoutServer() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let url = directory.appendingPathComponent("settings.json")
        let document = try bundledDocument("direct-zapret")
        let catalog = RecommendedCatalog(revision: 12, profiles: [RecommendedProfile(id: "direct-zapret", document: document)])
        let port = freePort()
        let fake = try FakeHelper { command, request, fd in
            if command == "start" {
                precondition((request["node"] as? [String:Any])?["serverless"] as? Bool == true)
            }
            FakeHelper.send(fd, running: command == "start", port: Int(port),
                            policy: command == "policy" ? ["strategy":"general-exp","entries":[]] : nil)
            return true
        }
        let service = ProxyService(settingsURL: url, profile: { throw ProxyError("Unexpected VLESS dependency") },
                                   checkTunnel: {}, clientFactory: { try HelperClient(path: fake.path, expectedUID: getuid()) })
        let initial = await service.prepareInitialProfile(catalog)
        precondition(initial.selectedProfileID == "recommended:direct-zapret")
        _ = await service.setPort(port)
        let active = await service.setEnabled(true)
        precondition(active.error == nil && active.running)
        let store = ServerStore(directory: directory)
        let before = fake.commands
        let changed = await service.changeServers({ library in
            for name in ["one", "two"] {
                try library.put(ProxyServer.fromLink("vless://11111111-1111-4111-8111-111111111111@\(name).example.com:443?security=tls", id: name))
            }
            library.cascade = ServerCascade(enabled: true)
        }, store: store)
        precondition(changed.error == nil && changed.running && fake.commands == before)
        await service.shutdown()
        fake.finish()
        print("PASS: direct profile starts without a server and stays connected when servers change")
    }

    static func checkDefaultRknRoutesWithoutServer() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let url = directory.appendingPathComponent("settings.json")
        let catalog = try RecommendedCatalog.load(directory: directory, key: "", routes: nil, applyingUpdate: false)
        let initial = await ProxyService(settingsURL: url).prepareInitialProfile(catalog)
        let saved = initial.configurations.first!
        precondition(initial.selectedProfileID == "recommended:configured" && saved.needsInitialValidation)
        precondition(saved.routes?.rkn == .init(withZapret: "zapret", withoutZapret: "warp"))
        precondition(saved.selection.custom?.usesExit("warp") == true)
        // Simulate consent in this test's private store. No registration or live connection.
        var fixture = try JSONDecoder().decode(ProxySettings.self, from: Data(contentsOf: url))
        fixture.warpAccepted = true
        let port = freePort()
        fixture.port = port
        try JSONEncoder().encode(fixture).write(to: url)
        var serverless: [Bool] = []
        let fake = try FakeHelper { command, request, fd in
            if command == "start" {
                let withoutServer = (request["node"] as? [String:Any])?["serverless"] as? Bool == true
                serverless.append(withoutServer)
                let selection = request["selection"] as! [String:Any]
                let custom = selection["custom"] as! [String:Any]
                let routing = custom["routing"] as! [String:Any]
                let rules = routing["rules"] as! [[String:Any]]
                let names = rules.filter { $0["outbound"] as? String == "vless" }
                    .flatMap { $0["domain"] as? [String] ?? [] }
                precondition(names.contains("gemini.google.com") && names.contains("ecs.office.com"))
                precondition(names.contains("accounts.google.com") == !withoutServer)
                precondition(names.contains("www.googleapis.com") == !withoutServer)
                precondition(!names.contains("play.googleapis.com"))
            }
            // Reject a change between configured servers. The failed session
            // and its rollback must both keep the Google VLESS rules.
            let failed = command == "start" && serverless.count == 3
            FakeHelper.send(fd, running: command == "start" && !failed, ok: !failed, port: Int(port),
                            policy: command == "policy" ? ["strategy":"general-exp","entries":[]] : nil)
            return true
        }
        let store = ServerStore(directory: directory)
        let service = ProxyService(settingsURL: url, profile: { try store.read().connectionData() },
                                   checkTunnel: {}, clientFactory: { try HelperClient(path: fake.path, expectedUID: getuid()) })
        let active = await service.setEnabled(true)
        precondition(active.error == nil && active.running && fake.commands.contains("validate"))
        precondition(active.configurations.first?.routes == saved.routes)
        precondition(active.configurations.first?.selection == saved.selection)
        precondition(active.configurations.first?.needsInitialValidation == false)
        let changed = await service.changeServers({ library in
            try library.put(ProxyServer.fromLink("vless://11111111-1111-4111-8111-111111111111@one.example.com:443?security=tls", id: "one"))
        }, store: store)
        precondition(changed.running && changed.error == nil)
        precondition(changed.configurations.first?.selection == saved.selection)
        let rolledBack = await service.changeServers({ library in
            try library.put(ProxyServer.fromLink("vless://11111111-1111-4111-8111-111111111111@two.example.com:443?security=tls", id: "two"), select: true)
        }, store: store)
        let restored = try store.read()
        precondition(rolledBack.running && rolledBack.error != nil && restored.selectedID == "one")
        await service.shutdown()
        fake.finish()
        precondition(serverless == [true, false, false, false])
        print("PASS: shared Google names join AI Studio with the first server and stay on VLESS during rollback")
    }

    static func checkFirstServerWhileConnected() async throws {
        let document = try bundledDocument("all-vless")
        let entry = RecommendedProfile(id: "all-vless", document: document)
        let first = try ProxyServer.fromLink("vless://11111111-1111-4111-8111-111111111111@one.example.com:443?security=tls", id: "one")
        let outbound = try JSONSerialization.jsonObject(with: first.outbound) as! [String: Any]
        let expectedSettings = outbound["settings"] as! NSDictionary
        let second = try ProxyServer.fromLink("vless://11111111-1111-4111-8111-111111111111@two.example.com:443?security=tls", id: "two")
        for (subscription, reject) in [(false, false), (true, false), (false, true)] {
            let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            defer { try? FileManager.default.removeItem(at: directory) }
            let store = ServerStore(directory: directory)
            let port = freePort()
            var serverless: [Bool] = []
            let fake = try FakeHelper { command, request, fd in
                if command == "start" {
                    let node = request["node"] as! [String: Any]
                    serverless.append(node["serverless"] as? Bool == true)
                    if serverless.count == 2 { precondition(node["settings"] as? NSDictionary == expectedSettings) }
                }
                let failed = command == "start" && reject && serverless.count == 2
                FakeHelper.send(fd, running: command == "start" && !failed, ok: !failed, port: Int(port),
                                policy: command == "policy" ? ["strategy": "general-exp", "entries": []] : nil)
                return true
            }
            let service = ProxyService(settingsURL: directory.appendingPathComponent("settings.json"),
                                       profile: { try store.read().connectionData() }, checkTunnel: {},
                                       installHelper: { throw ProxyError("Unexpected install") },
                                       clientFactory: { try HelperClient(path: fake.path, expectedUID: getuid()) })
            _ = await service.setPort(port)
            _ = await service.useRecommended(entry, copying: false)
            let active = await service.setEnabled(true)
            precondition(active.error == nil && active.running)
            let changed = await service.changeServers({ library in
                if subscription { try library.replaceSubscription("https://example.com/feed", nodes: [first], connected: true) }
                else { try library.put(first) }
            }, store: store)
            precondition(changed.running && changed.enabled)
            let saved = try store.read()
            if reject {
                precondition(changed.error != nil && saved.servers.isEmpty && saved.selectedID == nil)
            } else {
                precondition(changed.error == nil && saved.selectedID == first.id)
                let added = await service.changeServers({ try $0.put(second) }, store: store)
                precondition(added.running && added.error == nil)
            }
            await service.shutdown()
            fake.finish()
            precondition(serverless == (reject ? [true, false, true] : [true, false]))
        }
        print("PASS: first manual or subscribed server activates immediately, with rollback on rejection")
    }

    static func checkSettingsRecovery() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let url = directory.appendingPathComponent("settings.json")
        func service() -> ProxyService {
            ProxyService(settingsURL: url, checkTunnel: {},
                         installHelper: { throw ProxyError("Install failed") },
                         clientFactory: { throw ProxyError("Client unavailable") })
        }
        let personal = ProfileConfiguration(key: "personal", name: "test", fastRetry: true,
            selection: StrategySelection(), policy: PolicySnapshot(strategy: "", entries: []))
        let settings = ProxySettings(selectedProfileID: personal.key, configurations: [personal], warpAccepted: true)
        var raw = try JSONSerialization.jsonObject(with: JSONEncoder().encode(settings)) as! [String: Any]
        for port in [1, 41001, 65536] {
            raw["port"] = port
            try JSONSerialization.data(withJSONObject: raw).write(to: url)
            let proxy = service()
            let loaded = await proxy.resume()
            precondition(loaded.port == ProxySettings().port && loaded.selectedProfileID == personal.key && loaded.fastRetry)
            let failed = await proxy.setEnabled(true)
            precondition(failed.error == "Install failed" && !failed.enabled)
            let saved = try JSONDecoder().decode(ProxySettings.self, from: Data(contentsOf: url))
            precondition(saved.port == loaded.port && saved.selectedProfileID == personal.key && saved.warpAccepted == true)
            precondition(saved.configurations?.map(\.key) == [personal.key] && saved.configurations?.first?.fastRetry == true)
        }
        let unselected = Data(#"{"port": 49956, "lastEnabled": false}"#.utf8)
        try unselected.write(to: url)
        let blocked = await service().setEnabled(true)
        let unchanged = try Data(contentsOf: url)
        precondition(blocked.error == "Выберите профиль" && unchanged == unselected)

        for data in [Data(#"{"configurations":["#.utf8), Data(#"{"configurations":"bad","port":49956,"lastEnabled":false}"#.utf8)] {
            try data.write(to: url)
            let proxy = service()
            let loaded = await proxy.resume()
            let failed = await proxy.setEnabled(true)
            let edited = await proxy.setPort(freePort())
            let original = try Data(contentsOf: url)
            precondition(loaded.error != nil && failed.error != nil && edited.error != nil && original == data)
        }
        print("PASS: invalid ports preserve personal settings and failed actions leave unreadable settings intact")
    }

    static func checkRecommendedSelection() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let url = directory.appendingPathComponent("settings.json")
        let document = try bundledDocument("all-vless")
        let entry = RecommendedProfile(id: "all-vless", document: document)
        let port = freePort()
        var starts = 0
        let fake = try FakeHelper { command, _, fd in
            if command == "start" { starts += 1 }
            let reject = command == "start" && starts == 2
            FakeHelper.send(fd, running: command == "start" && !reject, ok: !reject, port: Int(port),
                            policy: command == "policy" ? ["strategy": "general-exp", "entries": []] : nil)
            return true
        }
        let service = ProxyService(settingsURL: url, profile: { Data("{}".utf8) }, checkTunnel: {},
                                   clientFactory: { try HelperClient(path: fake.path, expectedUID: getuid()) })
        _ = await service.setPort(port)
        let empty = await service.resume()
        precondition(empty.selectedProfileID == nil)
        let original = RecommendedCatalog(revision: 1, profiles: [entry])
        let withoutSelection = await service.applySelectedRecommendation(from: original)
        precondition(withoutSelection.selectedProfileID == nil && fake.commands.isEmpty)
        let blocked = await service.setEnabled(true)
        precondition(blocked.error == "Выберите профиль" && fake.commands.isEmpty)
        let copy = await service.useRecommended(entry, copying: true)
        precondition(copy.error == nil && copy.selectedProfileID == nil && copy.configurations.count == 1)
        let personalSnapshot = copy.configurations[0]
        let retired = personalSnapshot.copied(to: "recommended:githubassets-vless", name: "Old")
        let base = personalSnapshot.copied(to: "recommended:youtube-3ggl-direct", name: "Base")
        for selectedID in [retired.key, base.key, personalSnapshot.key] {
            var settings = ProxySettings(selectedProfileID: selectedID, configurations: [personalSnapshot, retired, base])
            precondition(settings.migrateMergedRecommendation())
            precondition(!settings.migrateMergedRecommendation())
            precondition(settings.selectedProfileID == (selectedID == retired.key ? base.key : selectedID))
            precondition(settings.configurations?.count == 2)
            precondition(settings.configurations?.first(where: { $0.key == base.key })?.name == (selectedID == retired.key ? retired.name : base.name))
            precondition(settings.configurations?.contains(where: { $0.key == personalSnapshot.key }) == true)
        }
        let restored = await ProxyService(settingsURL: url).resume()
        precondition(restored.error == nil && restored.selectedProfileID == nil)
        let selected = await service.useRecommended(entry, copying: false)
        precondition(selected.error == nil && selected.selectedProfileID == entry.key && selected.configurations.count == 2)
        // A pre-switches snapshot can still carry a template name on disk.
        let current = try RecommendedCatalog.load(directory: directory, key: entry.key, routes: nil, applyingUpdate: false)
        let installed = selected.configurations.first { $0.key == entry.key }!
        let exported = try EditableProfileConfiguration(installed)
        precondition(installed.name == document.name && exported.name == "Встроенный профиль")
        precondition(current.profiles.count == 1 && current.profiles.first?.document == exported)
        precondition(current.update(for: installed) == nil)
        let duplicate = await service.useRecommended(current.profiles[0], copying: true)
        precondition(duplicate.configurations.last?.name == "Встроенный профиль (2)")
        precondition(duplicate.configurations.first?.name == personalSnapshot.name)
        var changed = document
        changed.fastRetry.toggle()
        let newer = RecommendedCatalog(revision: 2, profiles: [RecommendedProfile(id: entry.id, document: changed)])
        let updated = await service.applySelectedRecommendation(from: newer)
        precondition(updated.error == nil && updated.configurations.first(where: { $0.key == entry.key })?.fastRetry == changed.fastRetry)
        precondition(updated.configurations.first(where: { $0.key != entry.key })?.fastRetry == document.fastRetry)
        precondition(!fake.commands.contains("start"))
        let connected = await service.setEnabled(true)
        precondition(connected.running && connected.error == nil)
        var next = document
        next.youtubeStartupRetry = false
        let latest = RecommendedCatalog(revision: 3, profiles: [RecommendedProfile(id: entry.id, document: next)])
        let failed = await service.applySelectedRecommendation(from: latest)
        precondition(failed.error != nil && failed.running && failed.activeConfiguration?.fastRetry == changed.fastRetry)
        let applied = await service.applySelectedRecommendation(from: latest)
        precondition(applied.error == nil && applied.running && applied.selectedProfileID == entry.key)
        precondition(applied.activeConfiguration?.fastRetry == next.fastRetry)
        let commands = fake.commands
        _ = await service.applySelectedRecommendation(from: latest)
        precondition(fake.commands == commands)
        let personalID = copy.configurations[0].key
        _ = await service.selectConfiguration(personalID)
        let beforePersonal = fake.commands
        let personal = await service.applySelectedRecommendation(from: newer)
        precondition(personal.selectedProfileID == personalID && fake.commands == beforePersonal)
        await service.shutdown()
        fake.finish()
        print("PASS: one-step catalog updates apply selected rules offline and live, roll back on failure, and preserve personal profiles")
    }

    static func checkNetworkProfiles() async throws {
        let root = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let settingsURL = root.appendingPathComponent("settings.json")
        // Existing settings migrate without creating a network-specific rule.
        try Data("{\"port\":49956,\"lastEnabled\":false}".utf8).write(to: settingsURL)
        let service = ProxyService(settingsURL: settingsURL, checkTunnel: {})
        let old = await service.state()
        precondition(old.selection.networkProfiles == nil)
        let profile = NetworkRuleProfile(key: String(repeating: "a", count: 64), name: "Office Wi-Fi",
            strategy: "general-exp", ipset: "cloudflare",
            rules: [NetworkDomainRule(domain: "githubassets.com", route: "vless")])
        let saved = await service.setNetworkProfiles([profile])
        precondition(saved.error == nil && !saved.enabled && !saved.running)
        let reloaded = ProxyService(settingsURL: settingsURL, checkTunnel: {})
        let state = await reloaded.state()
        precondition(state.selection.networkProfiles == [profile])
        var bad = profile; bad.rules[0].domain = "https://example.com/path"
        let rejected = await service.setNetworkProfiles([bad])
        precondition(rejected.error != nil && rejected.selection.networkProfiles == [profile])
        let persisted = try JSONDecoder().decode(ProxySettings.self, from: Data(contentsOf: settingsURL))
        precondition(persisted.selection?.networkProfiles == [profile])
        let removed = await service.setNetworkProfiles([])
        precondition(removed.selection.networkProfiles == [] && !removed.enabled)
        print("PASS: network profile migration, persistence, rejected edits and removal")
    }

    static func checkNetworkProfileRollback() async throws {
        let root = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let settings = root.appendingPathComponent("settings.json")
        let fd = socket(AF_INET, SOCK_STREAM, 0)
        var address = sockaddr_in(); address.sin_family = sa_family_t(AF_INET)
        address.sin_addr.s_addr = inet_addr("127.0.0.1")
        var length = socklen_t(MemoryLayout<sockaddr_in>.size)
        withUnsafeMutablePointer(to: &address) { p in p.withMemoryRebound(to: sockaddr.self, capacity: 1) {
            precondition(Darwin.bind(fd, $0, length) == 0); precondition(getsockname(fd, $0, &length) == 0)
        } }
        let port = UInt16(bigEndian: address.sin_port); Darwin.close(fd)
        try JSONEncoder().encode(ProxySettings(port: port, lastEnabled: true)).write(to: settings)
        var running = false
        var rejectNext = false
        var starts: [[[String: Any]]] = []
        let fake = try FakeHelper { command, request, fd in
            if command == "start" {
                let profiles = (request["selection"] as? [String: Any])?["networkProfiles"] as? [[String: Any]] ?? []
                starts.append(profiles)
                if rejectNext {
                    rejectNext = false
                    FakeHelper.send(fd, running: false, ok: false, port: Int(port)); return true
                }
                running = true
            }
            if command == "stop" { running = false }
            FakeHelper.send(fd, running: running, port: Int(port)); return true
        }
        let service = ProxyService(settingsURL: settings, profile: { Data("{}".utf8) }, checkTunnel: {},
            clientFactory: { try HelperClient(path: fake.path, expectedUID: getuid()) })
        let started = await service.resume(); precondition(started.running)
        let office = NetworkRuleProfile(key: String(repeating: "a", count: 64), name: "Office",
            strategy: "general-exp", ipset: "cloudflare", rules: [NetworkDomainRule(domain: "githubassets.com", route: "vless")])
        let saved = await service.setNetworkProfiles([office]); precondition(saved.error == nil && saved.running)
        precondition(starts.last?.first?["key"] as? String == office.key, "Profiles were lost at the IPC boundary")
        var changed = office; changed.rules[0].route = "direct"; rejectNext = true
        let rolledBack = await service.setNetworkProfiles([changed])
        precondition(rolledBack.error != nil && rolledBack.running && rolledBack.enabled)
        precondition(rolledBack.selection.networkProfiles == [office])
        let disk = try JSONDecoder().decode(ProxySettings.self, from: Data(contentsOf: settings))
        precondition(disk.selection?.networkProfiles == [office] && disk.lastEnabled)
        precondition(starts.count == 4, "Failed profile must restart the previous configuration")
        await service.shutdown(); fake.finish()
        print("PASS: network profile IPC and rollback after failed activation")
    }

    static func checkLiveSocket() async throws {
        let files = FileManager.default
        let home = URL(fileURLWithPath: "/tmp/v2-\(UUID().uuidString.prefix(16))")
        try files.createDirectory(at: home, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        defer { try? files.removeItem(at: home) }
        let directory = home.appendingPathComponent("Library/Application Support/com.jellybebra.zapret-cudy")
        let socket = directory.appendingPathComponent("live.sock")
        try files.createDirectory(at: directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try Data("keep".utf8).write(to: socket)
        do {
            _ = try LiveProfileServer(directory: directory) { _ in Data() }
            fatalError("Replaced a regular file")
        } catch {}
        let original = try Data(contentsOf: socket)
        precondition(original == Data("keep".utf8))
        try files.removeItem(at: socket)
        let server = try LiveProfileServer(directory: directory) { request in
            guard request.command == .status else { throw ProxyError("test rejection") }
            return Data(#"{"running":true}"#.utf8)
        }
        defer { withExtendedLifetime(server) {} }
        let attrs = try files.attributesOfItem(atPath: socket.path)
        precondition((attrs[.posixPermissions] as? NSNumber)?.intValue == 0o600)
        let tool = Bundle.main.executableURL!.deletingLastPathComponent().appendingPathComponent("v2dpi-agent")
        try await Task.detached {
            for command in ["status", "caches"] {
                let client = Process(), pipe = Pipe()
                client.executableURL = tool
                client.environment = ["HOME": home.path]
                client.arguments = ["live", command]
                client.standardOutput = pipe
                try client.run()
                let data = pipe.fileHandleForReading.readDataToEndOfFile()
                client.waitUntilExit()
                let value = try JSONSerialization.jsonObject(with: data) as! [String:Any]
                if command == "status" {
                    precondition(client.terminationStatus == 0 && value["running"] as? Bool == true)
                } else {
                    precondition(client.terminationStatus == 1 && value["error"] as? String == "test rejection")
                }
            }
        }.value
        print("PASS: live socket permissions and CLI success and failure replies")
    }

    static func checkLiveProfile() async throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: url) }
        var selection = StrategySelection()
        selection.custom = CustomPolicyConfiguration(routing: .object(["rules": .array([]), "final": .string("direct")]),
            dns: .object(["servers": .array([]), "rules": .array([])]), dpiArguments: [], lists: ["test.txt": "example.com"])
        let selected = ProfileConfiguration(key: "recommended:configured", name: "Original", fastRetry: false,
            selection: selection, policy: PolicySnapshot(strategy: "general-exp", entries: []))
        let port = freePort()
        var settings = ProxySettings(port: port, selectedProfileID: selected.key, configurations: [selected], lastEnabled: true)
        settings.wireguard = "private-fixture"
        let initial = try JSONEncoder().encode(settings)
        try initial.write(to: url)
        var running = false, reject = "", key = "network-A"
        let fake = try FakeHelper { command, request, fd in
            let failure = command == reject
            if failure { reject = "" }
            if command == "start" { running = !failure }
            if command == "stop" { running = false }
            FakeHelper.send(fd, running: running, ok: !failure, port: Int(port),
                policy: command == "policy" ? ["strategy": "general-exp", "entries": []] : nil,
                networkKey: command == "network" ? key : nil)
            return true
        }
        let service = ProxyService(settingsURL: url, checkTunnel: {},
            clientFactory: { try HelperClient(path: fake.path, expectedUID: getuid()) })
        let first = await service.resume()
        precondition(first.running)
        var draft = try await service.liveExport()
        let text = String(decoding: try JSONEncoder().encode(draft), as: UTF8.self)
        precondition(!text.contains("private-fixture") && !text.contains(key))
        draft.document.lists["test.txt"] = "trial.example.com"
        for issue in ["validate", "stale", "timeout", "exit", "start"] {
            reject = issue
            var sample = draft
            if issue == "stale" { key = "network-B" }
            if issue == "exit" { sample.document.routing = .object(["rules": .array([]), "final": .string("vless")]) }
            let stops = fake.commands.filter { $0 == "stop" }.count
            do { try await service.beginTrial(sample, seconds: issue == "timeout" ? 301 : 15); fatalError("Trial should fail") }
            catch {}
            key = "network-A"
            let state = await service.state()
            precondition(state.running && state.activeConfiguration?.selection == selection)
            if issue != "start" { precondition(stops == fake.commands.filter { $0 == "stop" }.count) }
        }
        reject = ""
        try await service.beginTrial(draft, seconds: 10)
        let firstTrial = await service.liveTrial!
        let preview = await service.state()
        precondition(preview.running && preview.activeConfiguration?.selection.custom?.lists == draft.document.lists)
        precondition(preview.configurations.first?.selection == selection)
        do { try await service.beginTrial(draft, seconds: 10); fatalError("Concurrent trial") } catch {}
        do { try await service.rollbackTrial(UUID()); fatalError("Stale rollback") } catch {}
        try await service.rollbackTrial(firstTrial.id)
        try await service.beginTrial(draft, seconds: 10)
        key = "network-B"
        let restored = await service.refresh()
        precondition(restored.running && restored.activeConfiguration?.selection == selection)
        key = "network-A"
        try await service.beginTrial(draft, seconds: 5)
        let timeout = ContinuousClock.now.advanced(by: .seconds(8))
        while await service.liveTrial != nil && ContinuousClock.now < timeout {
            try await Task.sleep(for: .milliseconds(50))
        }
        let expired = await service.state()
        precondition(expired.running && expired.activeConfiguration?.selection == selection, expired.error ?? "Trial did not expire")
        let onDisk = try Data(contentsOf: url)
        precondition(onDisk == initial, "Trial changed settings")
        try await service.beginTrial(draft, seconds: 5)
        let stopped = await service.setEnabled(false)
        let cleared = await service.liveTrial
        precondition(!stopped.running && cleared == nil)
        await service.shutdown()
        fake.finish()
        print("PASS: live validation, rollback on failure, network change, manual rollback, timeout and disable")
    }

    static func checkCompleteConfigurationSwitching() async throws {
        let root = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let url = root.appendingPathComponent("settings.json")
        let keyA = String(repeating: "a", count: 64), keyB = String(repeating: "b", count: 64)
        let policy = PolicySnapshot(strategy: "general-exp", entries: [])
        var selection = StrategySelection()
        selection.custom = CustomPolicyConfiguration(routing: .object(["rules": .array([.object(["domain": .string("work.example.com"), "outbound": .string("vless")])]), "final": .string("direct")]),
            dns: .object(["servers": .array([]), "rules": .array([])]), dpiArguments: [], lists: ["test.txt": "example.com\n"])
        let base = ProfileConfiguration(key: "default", name: "Default", fastRetry: false, selection: selection, policy: policy)
        let a = base.copied(to: keyA, name: "Office")
        var b = base.copied(to: keyB, name: "Other"); b.fastRetry = true
        var settings = ProxySettings(port: 49945, lastEnabled: true)
        settings.defaultConfiguration = base; settings.configurations = [a, b]
        try JSONEncoder().encode(settings).write(to: url)
        var current = keyA, running = false, drift = false, rejectStart = false, invalidConfig = false
        var starts: [[String: Any]] = []
        var globalServer = "shared", activePort = 49945
        let fake = try FakeHelper { command, request, fd in
            if command == "validate" {
                precondition(request["node"] == nil, "Profile validation must not depend on a VLESS server")
                if invalidConfig { FakeHelper.send(fd, running: running, ok: false, port: activePort); return true }
            }
            if command == "start" {
                precondition(request["networkKey"] == nil, "Manual profile must not be bound to Wi-Fi")
                precondition(((request["selection"] as? [String: Any])?["networkProfiles"] as? [Any])?.isEmpty != false)
                starts.append(request)
                if rejectStart { rejectStart = false; running = false; FakeHelper.send(fd, ok: false, port: activePort); return true }
                running = true; activePort = request["port"] as! Int
            }
            if command == "stop" { running = false }
            FakeHelper.send(fd, running: running, port: activePort,
                policy: command == "policy" ? ["strategy": drift ? "changed" : "general-exp", "entries": []] : nil,
                networkKey: command == "network" ? current : nil)
            return true
        }
        let service = ProxyService(settingsURL: url, profile: { try JSONSerialization.data(withJSONObject: ["marker": globalServer]) }, checkTunnel: {}, clientFactory: { try HelperClient(path: fake.path, expectedUID: getuid()) })
        let first = await service.resume(); precondition(first.running && first.activeConfiguration?.name == "Office")
        let idA = first.selectedProfileID!, idB = first.configurations.first { $0.name == "Other" }!.key
        precondition(idA != keyA && idB != keyB)
        let migrated = try JSONDecoder().decode(ProxySettings.self, from: Data(contentsOf: url))
        precondition(migrated.defaultConfiguration == nil && migrated.selectedProfileID == idA && migrated.configurations?.count == 3)
        precondition(first.configurations.allSatisfy { $0.selection.networkProfiles == nil })
        current = keyB
        let moved = await service.networkDidWake()!
        precondition(moved.running && moved.selectedProfileID == idA && !moved.fastRetry, "Network changes must retain the chosen profile")
        precondition(fake.commands.filter { $0 == "network" }.count == 2, "Check the network only for migration and wake readiness")
        globalServer = "new-shared"
        let second = await service.selectConfiguration(idB)
        precondition(second.running && second.selectedProfileID == idB && second.fastRetry)
        precondition((starts.last?["node"] as? [String: Any])?["marker"] as? String == "new-shared")
        let startsBeforeCopies = starts.count
        let copied = await service.createConfiguration(copying: idB)
        precondition(copied.error == nil && copied.selectedProfileID == idB && copied.configurations.contains { $0.name == "Other (2)" })
        let copiedAgain = await service.createConfiguration(copying: idB)
        precondition(copiedAgain.configurations.contains { $0.name == "Other (3)" } && starts.count == startsBeforeCopies)
        let order = copiedAgain.configurations.map(\.key)
        let personal = order.filter { $0 != idB }
        let sorted = await service.reorderConfigurations(Array(personal.reversed()), catalogKeys: [idB])
        precondition(sorted.error == nil && sorted.selectedProfileID == idB)
        precondition(sorted.configurations.map(\.key).firstIndex(of: idB) == order.firstIndex(of: idB))
        precondition(sorted.configurations.map(\.key).filter { $0 != idB } == Array(personal.reversed()))
        let stale = await service.reorderConfigurations([idB], catalogKeys: [idB])
        precondition(stale.error != nil && stale.configurations.map(\.key) == sorted.configurations.map(\.key))
        let copy = copiedAgain.configurations.first { $0.name == "Other (2)" }!
        var editedCopy = copy; editedCopy.selection.custom!.lists["test.txt"] = "changed.example.com\n"
        let edited = await service.saveConfiguration(editedCopy)
        precondition(edited.error == nil && edited.configurations.first { $0.key == idB }!.selection.custom!.lists["test.txt"] == "example.com\n")
        var renamed = edited.configurations.first { $0.key == idB }!; renamed.name = "Работа"
        let renamedState = await service.saveConfiguration(renamed)
        precondition(renamedState.error == nil && starts.count == startsBeforeCopies, "Renaming must not reconnect")
        var replacement = try EditableProfileConfiguration(renamed)
        replacement.name = "Имя из файла"
        replacement.fastRetry.toggle()
        let replaced = await service.importConfiguration(replacement, replacing: idB)
        precondition(replaced.error == nil && replaced.running && replaced.selectedProfileID == idB)
        precondition(replaced.configurations.map(\.key) == renamedState.configurations.map(\.key))
        precondition(replaced.activeConfiguration?.name == "Работа" && replaced.fastRetry == replacement.fastRetry)
        precondition(starts.count == startsBeforeCopies + 1, "Applying an active replacement must reconnect once")
        let imported = await service.importConfiguration(replacement)
        precondition(imported.error == nil && imported.configurations.last?.name == "Имя из файла")
        precondition(imported.selectedProfileID == idB && starts.count == startsBeforeCopies + 1)
        var duplicateName = copy; duplicateName.name = "работа"
        let rejectedName = await service.saveConfiguration(duplicateName)
        precondition(rejectedName.error != nil && rejectedName.running)
        invalidConfig = true
        let beforeInvalid = fake.commands.count
        let invalid = await service.importConfiguration(try EditableProfileConfiguration(renamed), replacing: idB)
        precondition(invalid.error != nil && invalid.running && invalid.fastRetry == replacement.fastRetry)
        precondition(!fake.commands.dropFirst(beforeInvalid).contains("stop"))
        invalidConfig = false
        rejectStart = true
        let rollback = await service.selectConfiguration(idA)
        precondition(rollback.running && rollback.selectedProfileID == idB && rollback.enabled && rollback.error != nil)
        let rejectedDelete = await service.removeConfiguration(idB); precondition(rejectedDelete.error != nil)
        let removedCopy = await service.removeConfiguration(copy.key); precondition(removedCopy.error == nil && !removedCopy.configurations.contains { $0.key == copy.key })
        let badPort = await service.setPort(80); precondition(badPort.running && badPort.port == 49945 && badPort.error != nil)
        _ = await service.setEnabled(false)
        let stoppedCount = starts.count
        let offline = ProxyService(settingsURL: url, clientFactory: {
            fatalError("Selecting or copying a saved profile offline must never contact the system helper")
        })
        let offlineCopy = await offline.createConfiguration(copying: idB)
        precondition(offlineCopy.error == nil && offlineCopy.selectedProfileID == idB)
        precondition(offlineCopy.configurations.last?.name == "Работа (2)")
        let selectedWhileOff = await offline.selectConfiguration(idA)
        precondition(selectedWhileOff.error == nil && !selectedWhileOff.enabled)
        precondition(!selectedWhileOff.running && selectedWhileOff.selectedProfileID == idA && starts.count == stoppedCount)
        let disk = try JSONDecoder().decode(ProxySettings.self, from: Data(contentsOf: url))
        precondition(disk.selectedProfileID == idA && disk.port == 49945)
        _ = await service.selectConfiguration(idA)
        drift = true
        let changed = await service.setEnabled(true); precondition(!changed.running && changed.error != nil && starts.count == stoppedCount)
        await service.shutdown(); fake.finish()
        precondition(ProfileConfiguration.copyName("Work (2)", among: ["Work", "Work (2)", "work (3)"]) == "Work (4)")
        let longName = String(repeating: "Я", count: 100)
        precondition(ProfileConfiguration.copyName(longName, among: [longName]) == String(longName.prefix(96)) + " (2)")
        settings.lastEnabled = false
        for networkKey: String? in [String(repeating: "c", count: 64), nil] {
            try JSONEncoder().encode(settings).write(to: url)
            let helper = try FakeHelper { command, _, fd in
                FakeHelper.send(fd, ok: command != "network" || networkKey != nil,
                    policy: command == "policy" ? ["strategy": "general-exp", "entries": []] : nil,
                    networkKey: command == "network" ? networkKey : nil)
                return true
            }
            let migration = ProxyService(settingsURL: url, clientFactory: {
                try HelperClient(path: helper.path, expectedUID: getuid())
            })
            let migrated = await migration.resume()
            let saved = try JSONDecoder().decode(ProxySettings.self, from: Data(contentsOf: url))
            let defaultID = migrated.configurations.first { $0.name == base.name }?.key
            precondition(migrated.error == nil && defaultID != nil && saved.selectedProfileID == defaultID,
                         "An unknown or unavailable network must retain the legacy default profile")
            await migration.shutdown(); helper.finish()
        }
        print("PASS: manual profiles, migration, selection persistence, copy isolation/names, rollback, global server/port and no Wi-Fi switching")
    }

    static func checkLegacyCaptureSnapshot() throws {
        let exclusions = ["0.0.0.0/8", "10.0.0.0/8"]
        let oldExclusions = ["0.0.0.0/8", "VLESS-сервер /32", "1.1.1.1/32", "8.8.8.8/32", "10.0.0.0/8"]
        func snapshot(_ addresses: [String], autoRoute: Bool = true, route: String = "direct") throws -> PolicySnapshot {
            let json = try JSONSerialization.data(withJSONObject: ["route_exclude_address": addresses, "auto_route": autoRoute])
            return PolicySnapshot(strategy: "local", entries: [
                PolicyEntry(id: "capture", section: "Захват трафика", title: "TUN и исключения", outcome: "Система", source: "Встроенное правило",
                    summary: "route_exclude_address: " + addresses.joined(separator: ", "), details: String(decoding: json, as: UTF8.self)),
                PolicyEntry(id: "route-final", section: "Маршрутизация", title: "Маршрут по умолчанию", outcome: route, source: "", summary: "", details: route),
            ])
        }
        let current = try snapshot(exclusions), old = try snapshot(oldExclusions)
        precondition(current.matchesSaved(old))
        let differentCapture = try snapshot(oldExclusions, autoRoute: false)
        let differentRules = try snapshot(oldExclusions, route: "vless")
        let differentExclusions = try snapshot(oldExclusions + ["192.0.2.0/24"])
        precondition(!current.matchesSaved(differentCapture) && !current.matchesSaved(differentRules) && !current.matchesSaved(differentExclusions))
    }

    static func checkEditableConfiguration() throws {
        func entry(_ id: String, _ section: String, _ details: String, title: String = "Rule") -> PolicyEntry {
            PolicyEntry(id: id, section: section, title: title, outcome: "", source: "", summary: "", details: details)
        }
        let policy = PolicySnapshot(strategy: "general-exp", entries: [
            entry("route-0", "Маршрутизация", "{\"domain_suffix\":\"example.com\",\"outbound\":\"vless\"}"),
            entry("route-final", "Маршрутизация", "{\"outbound\":\"dpi\"}"),
            entry("dns-default", "DNS", "{\"servers\":[{\"type\":\"udp\",\"tag\":\"custom\",\"server\":\"192.0.2.53\",\"server_port\":5353}],\"final\":\"custom\"}"),
            entry("dns-0", "DNS", "{\"query_type\":\"AAAA\",\"action\":\"reject\"}"),
            entry("dpi-0", "DPI", "--filter-tcp=443\n--hostlist=[списки]/custom.txt\n--dpi-desync=multidisorder"),
            entry("dpi-1", "DPI", "--filter-udp=443\n--dpi-desync=fake"),
            entry("list", "Списки DPI", "example.com\n", title: "custom.txt")])
        let original = ProfileConfiguration(key: "default", name: "Default", fastRetry: true,
            selection: StrategySelection(), policy: policy)
        let document = try EditableProfileConfiguration(original)
        let originalText = try document.text()
        let fields = try JSONSerialization.jsonObject(with: Data(originalText.utf8)) as! [String: Any]
        precondition(fields["server"] == nil && fields["serverName"] == nil && fields["port"] == nil && fields["savedAt"] == nil)
        let restored = try EditableProfileConfiguration.parse(originalText).updating(original)
        precondition(restored.key == original.key && restored.fastRetry)
        precondition(restored.selection.custom!.dpiArguments == ["--filter-tcp=443", "--hostlist=[списки]/custom.txt", "--dpi-desync=multidisorder", "--new", "--filter-udp=443", "--dpi-desync=fake"])
        precondition(restored.selection.custom!.lists == ["custom.txt": "example.com\n"])
        guard case .object(let routing) = restored.selection.custom!.routing else { fatalError() }
        precondition(routing["final"] == .string("dpi"), "Default route must not be reset to direct")
        let again = try EditableProfileConfiguration(restored).text()
        precondition(again == originalText, "Editing a custom configuration must preserve every field")
        let fingerprint = ConnectionHistory.profileFingerprint(restored)
        precondition(fingerprint?.count == 12)
        precondition(fingerprint == ConnectionHistory.profileFingerprint(restored.copied(to: "other", name: "Другое имя")))
        var youtube = document
        youtube.youtubeStartupRetry = true
        let enabled = try EditableProfileConfiguration.parse(youtube.text()).updating(original)
        precondition(enabled.selection.custom?.youtubeStartupRetry == true)
        precondition(restored.selection.custom?.youtubeStartupRetry == nil)
        var invalid = try JSONSerialization.jsonObject(with: Data(originalText.utf8)) as! [String: Any]
        invalid["routeing"] = [:]
        do { _ = try EditableProfileConfiguration.parse(String(decoding: JSONSerialization.data(withJSONObject: invalid), as: UTF8.self)); fatalError("Unknown field accepted") } catch {}
        print("PASS: editable configuration preserves routing, DNS, DPI, lists and rejects unknown fields")
    }

    @MainActor
    static func checkUpdateRequiresClick() async throws {
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let app = root.appendingPathComponent("V2DPI.app")
        let bin = app.appendingPathComponent("Contents/MacOS")
        let cli = bin.appendingPathComponent("v2dpi-update")
        let calls = bin.appendingPathComponent("calls")
        let version = bin.appendingPathComponent("version")
        try files.createDirectory(at: bin, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        let info = ["CFBundleIdentifier": "com.jellybebra.zapret-cudy", "CFBundleShortVersionString": "0.1.1"]
        try PropertyListSerialization.data(fromPropertyList: info, format: .xml, options: 0)
            .write(to: app.appendingPathComponent("Contents/Info.plist"))
        let script = """
        #!/bin/sh
        echo "$1" >> "${0%/*}/calls"
        case "$1" in
          check)
            if [ ! -f "${0%/*}/version" ]; then echo "Сеть недоступна" >&2; exit 1; fi
            cat "${0%/*}/version" ;;
          download-macos) echo "progress 37 100"; exec /bin/sleep 30 ;;
        esac
        """
        try script.write(to: cli, atomically: true, encoding: .utf8)
        try files.setAttributes([.posixPermissions: 0o700], ofItemAtPath: cli.path)
        try Data().write(to: version)
        let updates = AppUpdates(app: app)
        precondition(updates.installedVersion == "0.1.1")
        func waitForCheck() async throws {
            for _ in 0..<200 where updates.checkStatus == .checking { try await Task.sleep(for: .milliseconds(25)) }
            precondition(updates.checkStatus != .checking)
        }
        updates.start()
        precondition(updates.checkStatus == .checking)
        try await waitForCheck()
        precondition(updates.checkStatus == .finished && updates.availableVersion == nil)
        let backgroundCalls = try String(contentsOf: calls, encoding: .utf8)
        precondition(backgroundCalls == "check\n")
        try files.removeItem(at: version)
        updates.check()
        updates.check()
        try await waitForCheck()
        precondition(updates.checkStatus == .failed("Сеть недоступна"))
        try Data("0.1.2".utf8).write(to: version)
        updates.check()
        try await waitForCheck()
        precondition(updates.checkStatus == .finished && updates.availableVersion == "0.1.2")
        updates.activate()
        for _ in 0..<200 {
            if (try? String(contentsOf: calls, encoding: .utf8)) == "check\ncheck\ncheck\ndownload-macos\n" { break }
            try await Task.sleep(for: .milliseconds(25))
        }
        let explicitCalls = try String(contentsOf: calls, encoding: .utf8)
        precondition(explicitCalls == "check\ncheck\ncheck\ndownload-macos\n")
        for _ in 0..<200 where updates.progress != .receiving(37, 100) { try await Task.sleep(for: .milliseconds(10)) }
        precondition(updates.progress?.percent == 37)
        updates.stopChecking()
        for _ in 0..<200 where updates.downloading { try await Task.sleep(for: .milliseconds(25)) }
        let stillInstalled = try StagedAppUpdate.metadata(at: app)
        precondition(!updates.downloading && stillInstalled["CFBundleShortVersionString"] as? String == "0.1.1")
        print("PASS: installed version, automatic and manual update checks, errors, retry and explicit download")
    }

    static func checkReconnectAfterUpdate() async throws {
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try files.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        let settings = root.appendingPathComponent("settings.json")
        let port = freePort()
        var saved = ProxySettings(port: port)
        try JSONEncoder().encode(saved).write(to: settings)
        let disabled = ProxyService(settingsURL: settings, installHelper: { fatalError("Installed while disabled") },
                                    clientFactory: { fatalError("Contacted helper while disabled") })
        let idle = await disabled.resume()
        precondition(!idle.running && !idle.enabled)
        let old = try FakeHelper { _, _, fd in FakeHelper.send(fd, version: "0.0.9"); return true }
        let current = try FakeHelper { command, _, fd in
            FakeHelper.send(fd, running: command == "start", port: Int(port)); return true
        }
        var installs = 0
        saved.lastEnabled = true
        try JSONEncoder().encode(saved).write(to: settings)
        let service = ProxyService(settingsURL: settings, profile: { Data("{}".utf8) }, checkTunnel: {},
            installHelper: { installs += 1 }, clientFactory: {
                try HelperClient(path: installs == 0 ? old.path : current.path, expectedUID: getuid())
            })
        let resumed = await service.resume()
        precondition(resumed.enabled && resumed.running && resumed.error == nil && installs == 1)
        precondition(old.commands == ["status"] && current.commands == ["status", "start"])
        await service.shutdown()
        old.finish(); current.finish()
        let nextLaunch = try FakeHelper { command, _, fd in
            FakeHelper.send(fd, running: command == "start", port: Int(port)); return true
        }
        let compatible = ProxyService(settingsURL: settings, profile: { Data("{}".utf8) }, checkTunnel: {},
            installHelper: { fatalError("Reinstalled a compatible helper") }, clientFactory: {
                try HelperClient(path: nextLaunch.path, expectedUID: getuid())
            })
        let reconnected = await compatible.resume()
        precondition(reconnected.running && reconnected.error == nil)
        await compatible.shutdown()
        nextLaunch.finish()
        print("PASS: upgrade of a version-mismatched helper restores an enabled session and skips a disabled one")
    }

    static func checkReportPrivacy() {
        var history = ConnectionHistory()
        let secret = "vless://private@example.com /Users/private/key"
        var state = ProxyState()
        state.error = "DNS failed: " + secret
        history.transition(from: ProxyState(), to: state)
        precondition(history.events.count == 1 && history.events[0].contains("DNS") && !history.events[0].contains(secret))
        history.transition(from: state, to: state)
        precondition(history.events.count == 1)
        for _ in 0..<45 { history.record("Выход из сна") }
        precondition(history.events.count == 40)
        print("PASS: bounded shareable diagnostics omit raw errors and duplicate polls")
    }

    static func checkAppUpdate() throws {
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let app = root.appendingPathComponent("V2DPI.app")
        let staged = StagedAppUpdate(directory: root.appendingPathComponent("stage"), version: "0.1.2", installedVersion: "0.1.1")
        defer { try? files.removeItem(at: root) }
        func fixture(_ url: URL, _ version: String) throws {
            let contents = url.appendingPathComponent("Contents")
            try files.createDirectory(at: contents, withIntermediateDirectories: true)
            let info = ["CFBundleIdentifier": "com.jellybebra.zapret-cudy", "CFBundleShortVersionString": version]
            try PropertyListSerialization.data(fromPropertyList: info, format: .xml, options: 0)
                .write(to: contents.appendingPathComponent("Info.plist"))
        }
        try fixture(app, "0.1.9")
        try fixture(staged.bundle, "0.1.2")
        do { try staged.install(over: app); fatalError("Replaced a newer installation") } catch {}
        try fixture(app, "0.1.1")
        try staged.install(over: app)
        let installed = try StagedAppUpdate.metadata(at: app)
        let previous = try StagedAppUpdate.metadata(at: staged.bundle)
        precondition(installed["CFBundleShortVersionString"] as? String == "0.1.2")
        precondition(previous["CFBundleShortVersionString"] as? String == "0.1.1")
        staged.discard()
        precondition(files.fileExists(atPath: app.path))
        print("PASS: verified update exchanges bundles and preserves a concurrent newer installation")
    }

    static func freePort() -> UInt16 {
        // Pick a free task port, without binding a proxy or changing network settings.
        let socket = Darwin.socket(AF_INET, SOCK_STREAM, 0)
        var address = sockaddr_in()
        address.sin_family = sa_family_t(AF_INET)
        address.sin_addr.s_addr = inet_addr("127.0.0.1")
        var length = socklen_t(MemoryLayout<sockaddr_in>.size)
        withUnsafeMutablePointer(to: &address) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                precondition(Darwin.bind(socket, $0, length) == 0)
                precondition(getsockname(socket, $0, &length) == 0)
            }
        }
        Darwin.close(socket)
        return UInt16(bigEndian: address.sin_port)
    }

    static func checkSleepRecovery() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let url = root.appendingPathComponent("settings.json")
        let port = freePort()
        let config = ProfileConfiguration(key: "test", name: "Test", fastRetry: false,
            selection: StrategySelection(), policy: PolicySnapshot(strategy: "general-exp", entries: []))
        try JSONEncoder().encode(ProxySettings(port: port, selectedProfileID: config.key,
            configurations: [config], lastEnabled: true)).write(to: url)
        func savedEnabled() throws -> Bool {
            try JSONDecoder().decode(ProxySettings.self, from: Data(contentsOf: url)).lastEnabled
        }
        var running = false, networkReady = true, rejectStart = false
        let fake = try FakeHelper { command, _, fd in
            if command == "stop" { running = false }
            if command == "start" { running = !rejectStart }
            let failed = (command == "start" && rejectStart) || (command == "network" && !networkReady)
            FakeHelper.send(fd, running: running, ok: !failed, port: Int(port),
                policy: command == "policy" ? ["strategy": "general-exp", "entries": []] : nil)
            return true
        }
        let service = ProxyService(settingsURL: url, profile: { Data("{}".utf8) }, checkTunnel: {},
            clientFactory: { try HelperClient(path: fake.path, expectedUID: getuid()) })
        let initial = await service.resume()
        precondition(initial.running)

        // DarkWake can run the monitor without an NSWorkspace wake notification.
        running = false
        rejectStart = true
        let failed = await service.refresh()
        let saved = try savedEnabled()
        precondition(!failed.running && failed.error != nil && failed.enabled && saved,
                     "A failed background reconnect disabled recovery before lid open")
        let count = fake.commands.count
        _ = await service.refresh()
        precondition(!fake.commands.dropFirst(count).contains("start"), "Failed retries need a delay")

        networkReady = false
        let waiting = await service.networkDidWake()
        precondition(waiting?.enabled == true && !fake.commands.dropFirst(count).contains("start"))
        networkReady = true
        let raced = await service.refresh()
        let afterWake = try savedEnabled()
        precondition(raced.enabled && !raced.running && afterWake && fake.commands.last == "start",
                     "The network can disappear between the readiness check and start")
        rejectStart = false
        let restored = await service.networkDidWake()
        precondition(restored?.running == true && restored?.error == nil)

        running = false
        networkReady = false
        let beforeLoss = fake.commands.count
        let offline = await service.refresh()
        precondition(offline.enabled && !offline.running && !fake.commands.dropFirst(beforeLoss).contains("start"))
        networkReady = true
        let online = await service.refresh()
        precondition(online.running && online.error == nil, "Network return must work without another wake")
        networkReady = false
        _ = await service.networkDidWake()
        _ = await service.setEnabled(false)
        networkReady = true
        let disabled = await service.refresh()
        let manualOff = try savedEnabled()
        precondition(!disabled.running && !disabled.enabled && !manualOff)
        rejectStart = true
        let manual = await service.setEnabled(true)
        let afterManual = try savedEnabled()
        precondition(!manual.running && !manual.enabled && !afterManual)
        await service.shutdown()
        fake.finish()
        print("PASS: dark wake, lost route, failed recovery, network return and manual disable")
    }

    @MainActor
    static func checkConnectionControlAfterFailedResume() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let url = root.appendingPathComponent("settings.json")
        let config = ProfileConfiguration(key: "test", name: "Test", fastRetry: false,
            selection: StrategySelection(), policy: PolicySnapshot(strategy: "general-exp", entries: []))
        let port = freePort()
        try JSONEncoder().encode(ProxySettings(port: port, selectedProfileID: config.key,
            configurations: [config], lastEnabled: true)).write(to: url)
        var running = false
        let fake = try FakeHelper { command, _, fd in
            if command == "start" { running = true }
            if command == "stop" { running = false }
            FakeHelper.send(fd, running: running, port: Int(port),
                policy: command == "policy" ? ["strategy": "general-exp", "entries": []] : nil)
            return true
        }
        var firstConnection = true
        let service = ProxyService(settingsURL: url, profile: { Data("{}".utf8) }, checkTunnel: {}, clientFactory: {
            if firstConnection { firstConnection = false; throw ProxyError("Helper unavailable") }
            return try HelperClient(path: fake.path, expectedUID: getuid())
        })
        let model = ProxyModel(service: service)
        func waitFor(_ condition: () -> Bool) async throws {
            let deadline = ContinuousClock.now.advanced(by: .seconds(1))
            while !condition() {
                precondition(ContinuousClock.now < deadline, "Connection control timed out")
                try await Task.sleep(for: .milliseconds(5))
            }
        }
        try await waitFor { !model.busy && model.state.error != nil }
        precondition(model.state.enabled && !model.isConnected && fake.commands.isEmpty)
        model.isConnected.toggle()
        try await waitFor { !model.busy }
        precondition(model.isConnected && model.state.error == nil && fake.commands.filter { $0 == "start" }.count == 1)
        await withCheckedContinuation { done in model.shutdown { done.resume() } }
        fake.finish()
        print("PASS: failed auto-connect leaves the control off and one click retries the connection")
    }

    @MainActor
    static func checkManagementWindowBridge() async throws {
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try files.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        let child = root.appendingPathComponent("v2dpi-desktop")
        let secret = Data(repeating: 1, count: 32).base64EncodedString()
        let peerKey = Data(repeating: 3, count: 32).base64EncodedString()
        let conf = """
        [Interface]
        PrivateKey = \(secret)
        Address = 10.2.0.2/32
        [Peer]
        PublicKey = \(Data(repeating: 2, count: 32).base64EncodedString())
        AllowedIPs = 0.0.0.0/0
        Endpoint = 192.0.2.5:51820
        """
        let jsonConf = String(decoding: try JSONEncoder().encode(conf), as: UTF8.self)
        let fixture = """
        #!/bin/sh
        set -eu
        cd "$(dirname "$0")"
        test "$1" = "--native-bridge" && test "$3" = "settings"
        if [ ! -f first-run ]; then
            touch first-run
            exit 1
        fi
        echo '{"id":1,"command":"snapshot"}'
        IFS= read -r line && printf '%s' "$line" > snapshot
        echo '{"id":2,"command":"action","payload":{"type":"unsupported"}}'
        IFS= read -r line && printf '%s' "$line" > action
        echo '{"id":3,"command":"action","payload":{"type":"configureProfile","routes":{"myRules":[{"domain":"service.example.org","outbound":"warp","network":"tcp","port":443}],"ru":"warp","youtube":"vless","discord":"warp","telegram":"ws","telegramFallback":"direct","meta":"zapret","twitter":"warp","other":"mixedWarp","remaining":"direct"}}}'
        IFS= read -r line && printf '%s' "$line" > configured
        echo '{"id":4,"command":"profileDocument","payload":{"id":"recommended:configured"}}'
        IFS= read -r line && printf '%s' "$line" > exported
        printf '%s\\n' '{"id":5,"command":"action","payload":{"type":"configureProfile","proton":{"source":\(jsonConf),"server":{"name":"US-FREE#46","ip":"192.0.2.46","publicKey":"\(peerKey)"}},"routes":{"myRules":[{"domain":"service.example.org","outbound":"warp","network":"tcp","port":443}],"ru":"warp","youtube":"vless","discord":"warp","telegram":"ws","telegramFallback":"direct","meta":"zapret","twitter":"warp","rkn":{"withZapret":"zapret","withoutZapret":"warp"},"remaining":"direct"}}}'
        IFS= read -r line && printf '%s' "$line" > proton
        IFS= read -r line && printf '%s' "$line" > navigation
        IFS= read -r line && printf '%s' "$line" > reopen
        """
        try Data(fixture.utf8).write(to: child)
        try files.setAttributes([.posixPermissions: 0o700], ofItemAtPath: child.path)
        let settings = root.appendingPathComponent("settings.json")
        let fake = try FakeHelper { command, _, fd in
            FakeHelper.send(fd, policy: command == "policy" ? ["strategy": "general-exp", "entries": []] : nil)
            return true
        }
        let service = ProxyService(settingsURL: settings, installHelper: { preconditionFailure("Test must not install a helper") },
                                   clientFactory: { try HelperClient(path: fake.path, expectedUID: getuid()) })
        let model = ProxyModel(service: service)
        let limit = ContinuousClock.now.advanced(by: .seconds(5))
        while model.busy || model.state.selectedProfileID == nil {
            if let error = model.catalogError { throw ProxyError(error) }
            precondition(ContinuousClock.now < limit, "Built-in profile did not load")
            try await Task.sleep(for: .milliseconds(5))
        }
        let window = ManagementDesktop(model: model, finder: FinderModel(), updates: AppUpdates(), executable: child)
        defer { window.close() }
        func response(_ name: String) async throws -> [String: Any] {
            let path = root.appendingPathComponent(name)
            let expiry = ContinuousClock.now.advanced(by: .seconds(5))
            while ContinuousClock.now < expiry {
                if let data = try? Data(contentsOf: path),
                   let object = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] { return object }
                try await Task.sleep(for: .milliseconds(5))
            }
            throw ProxyError("Management bridge timed out: " + name)
        }
        window.show(.settings)
        let failureDeadline = ContinuousClock.now.advanced(by: .seconds(5))
        while window.failure == nil {
            precondition(ContinuousClock.now < failureDeadline, "Missing management process failure")
            try await Task.sleep(for: .milliseconds(5))
        }
        precondition(window.failure?.contains("неожиданно закрылось") == true)
        window.show()
        precondition(window.failure == nil)
        let first = try await response("snapshot")
        let snapshot = first["result"] as? [String: Any]
        precondition(first["id"] as? Int == 1 && snapshot?["servers"] is [Any] && snapshot?["selectedServer"] is NSNull)
        let second = try await response("action")
        precondition(second["id"] as? Int == 2 && second["error"] as? String == "Неизвестное действие")
        print("PASS: tray reports a desktop crash and can reopen the same page")
        precondition((snapshot?["profiles"] as? [Any])?.count == 1)
        precondition((snapshot?["routes"] as? [String: Any])?["youtube"] as? String == "zapret")
        precondition(snapshot?["needsVless"] as? Bool == true)
        precondition((snapshot?["routes"] as? [String: Any])?["rkn"] as? [String: String] == ["withZapret": "zapret", "withoutZapret": "warp"])
        precondition((snapshot?["routes"] as? [String: Any])?["telegramFallback"] as? String == "warp")
        let configured = try await response("configured")["result"] as? [String: Any]
        precondition(configured?["selectedProfile"] as? String == "recommended:configured")
        precondition((configured?["profiles"] as? [Any])?.count == 1 && configured?["needsVless"] as? Bool == true)
        precondition((configured?["routes"] as? [String: Any])?["youtube"] as? String == "vless")
        let configuredRoutes = configured?["routes"] as? [String: Any]
        precondition(configuredRoutes?["other"] == nil)
        precondition(configuredRoutes?["rkn"] as? [String: String] == ["withZapret": "zapret", "withoutZapret": "warp"])
        precondition(configuredRoutes?["telegramFallback"] as? String == "warp")
        precondition((configured?["routes"] as? [String: Any])?["ai"] == nil)
        let exported = try await response("exported")["result"] as? String
        let reply = try await response("proton")
        let updated = reply["result"] as? [String: Any]
        precondition(updated?["proton"] as? [String: String] == ["original":"Из файла","selected":"US-FREE#46"])
        let rendered = try JSONSerialization.data(withJSONObject: reply)
        precondition(!String(decoding: rendered, as: UTF8.self).contains(secret))
        let portable = try EditableProfileConfiguration.parse(exported ?? "")
        precondition(portable.name == "Встроенный профиль")
        precondition(portable.telegramWsFallback == "warp")
        let restored = await ProxyService(settingsURL: settings).state()
        let saved = restored.configurations.first { $0.key == restored.selectedProfileID }!
        precondition(saved.routes?.ru == "warp" && saved.routes?.scope == nil)
        precondition(saved.routes?.rkn == .init(withZapret: "zapret", withoutZapret: "warp") && saved.routes?.other == nil)
        precondition(saved.routes?.telegramFallback == "warp")
        precondition(saved.routes?.myRules?.count == 1 && exported?.contains("service.example.org") == true)
        precondition(saved.routes?.remaining == "direct" && saved.routes?.youtube == "vless" && saved.routes?.discord == "warp")
        let reloaded = try RecommendedCatalog.load(directory: root, key: saved.key, routes: saved.routes, applyingUpdate: false)
        precondition(reloaded.profiles.first?.document == portable && reloaded.update(for: saved) == nil)
        var automatic = saved.routes!
        automatic.telegramFallback = nil
        let reset = try RecommendedCatalog.load(directory: root, key: saved.key, routes: automatic, applyingUpdate: false)
        precondition(reset.profiles.first?.document.telegramWsFallback == "warp")
        print("PASS: Telegram reserve migration, WARP default, persistence and portable profile")
        var choices = saved.routes!
        try await model.configureProfile(saved.routes!, wireguard: conf)
        precondition(model.state.hasWireGuard && model.state.configurations.first { $0.key == saved.key }?.routes?.wireguardVia == nil)
        let peer: [String:Any] = ["name": "US-FREE#46", "ip": "192.0.2.46", "publicKey": peerKey]
        try await model.configureProfile(saved.routes!, proton: JSONSerialization.data(withJSONObject: ["server":peer]))
        let protonRestored = await ProxyService(settingsURL: settings).state()
        precondition(protonRestored.proton == ["original":"Из файла","selected":"US-FREE#46"])
        try await model.configureProfile(saved.routes!, proton: Data("{}".utf8))
        precondition(model.state.proton == ["original":"Из файла"])
        choices.wireguardVia = "warp"
        try await model.configureProfile(choices)
        let migratedRoutes = model.state.configurations.first { $0.key == saved.key }?.routes
        precondition(migratedRoutes?.wireguardVia == "warp" && migratedRoutes?.chatgpt == "proton")
        choices.chatgpt = "proton"
        choices.wireguardVia = "vless"
        try await model.configureProfile(choices)
        let wireguardState = await ProxyService(settingsURL: settings).state()
        let built = wireguardState.configurations.first { $0.key == saved.key }!
        choices.wireguardVia = "warp"
        precondition(wireguardState.hasWireGuard && built.routes == choices)
        let exportedWireGuard = try EditableProfileConfiguration(built).text()
        precondition(exportedWireGuard.contains("wireguard-warp") && !exportedWireGuard.contains("wireguard-vless") && !exportedWireGuard.contains(secret))
        precondition(!model.connectionReport(version: "test").contains(secret))
        do {
            try await model.configureProfile(choices, wireguard: "invalid")
            preconditionFailure("Accepted an invalid WireGuard configuration")
        } catch { precondition(!error.localizedDescription.contains(secret)) }
        let afterError = try JSONDecoder().decode(ProxySettings.self, from: Data(contentsOf: settings))
        precondition(afterError.wireguard == conf)
        var splitRoutes = saved.routes!
        splitRoutes.rkn = .init(withZapret: "proton", withoutZapret: "warp")
        splitRoutes.chatgpt = "vless"
        splitRoutes.discord = "proton"
        splitRoutes.foreign = "proton"
        splitRoutes.wireguardVia = "warp"
        try await model.configureProfile(splitRoutes)
        precondition(model.state.configurations.first { $0.key == saved.key }?.routes == splitRoutes)
        let restoredSplit = await ProxyService(settingsURL: settings).state()
        precondition(restoredSplit.configurations.first { $0.key == saved.key }?.routes == splitRoutes)
        try await model.configureProfile(saved.routes!)
        precondition(model.state.hasWireGuard)
        try await model.configureProfile(choices)
        try await model.configureProfile(saved.routes!, wireguard: "")
        let deleted = try JSONDecoder().decode(ProxySettings.self, from: Data(contentsOf: settings))
        precondition(deleted.wireguard == nil && !model.state.hasWireGuard)
        print("PASS: WireGuard import, private storage, rejected replacement, reactivation and removal")
        let copy = await service.useRecommended(reloaded.profiles[0], copying: true)
        precondition(copy.configurations.last?.routes == nil && copy.selectedProfileID == saved.key)
        window.show(.profiles)
        let event = try await response("navigation")
        precondition(event["event"] as? String == "navigate" && event["page"] as? String == "profiles")
        window.show()
        let reopened = try await response("reopen")
        precondition(reopened["event"] as? String == "show")
        await withCheckedContinuation { done in model.shutdown { done.resume() } }
        fake.finish()
        print("PASS: native bridge configures, exports, restores and copies one built-in profile and routes navigation")
    }

    static func checkPackagedUpdate(app: URL, compact: URL, full: URL) throws {
        let files = FileManager.default
        let version = try StagedAppUpdate.metadata(at: app)["CFBundleShortVersionString"] as! String
        let network = "Contents/Resources/network"
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try files.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? files.removeItem(at: root) }
        let downloader = root.appendingPathComponent("updater")
        try files.createSymbolicLink(at: root.appendingPathComponent("compact.zip"), withDestinationURL: compact)
        try files.createSymbolicLink(at: root.appendingPathComponent("full.zip"), withDestinationURL: full)
        try """
        #!/bin/sh
        set -eu
        cd "${0%/*}"
        echo "$1" >> calls
        case "$1" in
          download-macos) cp compact.zip "$3"; echo compact ;;
          download) cp full.zip "$3" ;;
          *) exit 1 ;;
        esac
        """.write(to: downloader, atomically: true, encoding: .utf8)
        try files.setAttributes([.posixPermissions: 0o700], ofItemAtPath: downloader.path)
        for damaged in [false, true] {
            let previous = root.appendingPathComponent("V2DPI.app")
            let engines = previous.appendingPathComponent(network)
            try files.createDirectory(at: engines, withIntermediateDirectories: true)
            let info = ["CFBundleIdentifier": "com.jellybebra.zapret-cudy", "CFBundleShortVersionString": "0.0.0"]
            try PropertyListSerialization.data(fromPropertyList: info, format: .xml, options: 0)
                .write(to: previous.appendingPathComponent("Contents/Info.plist"))
            for name in ["sing-box", "xray"] {
                try files.copyItem(at: app.appendingPathComponent(network).appendingPathComponent(name),
                                   to: engines.appendingPathComponent(name))
            }
            if damaged { try Data("damaged".utf8).write(to: engines.appendingPathComponent("xray")) }
            let staged = try UpdateJob().stage(version, app: previous, updater: downloader) { _ in }
            defer { staged.discard() }
            try staged.install(over: previous)
            let installed = try StagedAppUpdate.metadata(at: previous)
            precondition(installed["CFBundleShortVersionString"] as? String == version)
            let calls = root.appendingPathComponent("calls")
            let commands = try String(contentsOf: calls, encoding: .utf8)
            precondition(commands == (damaged ? "download-macos\ndownload\n" : "download-macos\n"))
            try files.removeItem(at: calls)
            try files.removeItem(at: previous)
        }
        print("PASS: verified and installed the compact app and recovered with the full package after damage")
    }

    static func main() async throws {
        let args = CommandLine.arguments
        if args.count == 5 && args[1] == "--packaged-update" {
            try checkPackagedUpdate(app: URL(fileURLWithPath: args[2]), compact: URL(fileURLWithPath: args[3]),
                                    full: URL(fileURLWithPath: args[4]))
            return
        }
        try await checkManagementWindowBridge()
        try checkAppUpdate()
        try await checkReconnectAfterUpdate()
        checkReportPrivacy()
        try await checkUpdateRequiresClick()
        try await checkConnectionControlAfterFailedResume()
        try await checkSleepRecovery()
        try checkEditableConfiguration()
        try checkLegacyCaptureSnapshot()
        try await checkLiveSocket()
        try await checkLiveProfile()
        try await checkCompleteConfigurationSwitching()
        // Policy lists exceed ordinary status replies. Reading them must retain
        // the selected profile, preserve Unicode, and leave the session usable.
        let policyText = String(repeating: "пример.example.com\n", count: 3000)
        let policyHelper = try FakeHelper { command, request, fd in
            if command == "policy" {
                precondition(request["networkKey"] as? String == String(repeating: "a", count: 64))
                FakeHelper.send(fd, policy: ["strategy": "local", "entries": [[
                    "id": "list-1", "section": "Списки DPI", "title": "Список", "outcome": "3000 записей",
                    "source": "Файл", "summary": "Домены", "details": policyText]]])
            } else { FakeHelper.send(fd) }
            return true
        }
        let policyClient = try HelperClient(path: policyHelper.path, expectedUID: getuid())
        let report = try policyClient.request("policy", networkKey: String(repeating: "a", count: 64)).policy!
        precondition(report.entries[0].details == policyText)
        precondition(report.entries[0].matches("ПРИМЕР.example"))
        precondition(!report.entries[0].matches("not-present.invalid"))
        _ = try policyClient.request("status")
        policyClient.disconnect(); policyHelper.finish()
        print("PASS: full policy IPC, large lists, Unicode search and session reuse")
        try await checkFirstConnectionWithoutServer()
        try await checkDefaultRknRoutesWithoutServer()
        try await checkFirstServerWhileConnected()
        try await checkSettingsRecovery()
        try await checkRecommendedSelection()
        try await checkNetworkProfiles()
        try await checkNetworkProfileRollback()
        try await checkServerProbes()
        try checkServerLibrary()
        // A suspended child ignores graceful exit and SIGTERM until continued.
        // Shutdown must reach SIGKILL without ever waiting indefinitely.
        let child = Process()
        child.executableURL = URL(fileURLWithPath: "/bin/sleep")
        child.arguments = ["60"]
        try child.run()
        kill(child.processIdentifier, SIGSTOP)
        let stopStart = ContinuousClock.now
        precondition(ProcessShutdown.stop(child))
        precondition(stopStart.duration(to: .now) < .seconds(5))
        print("PASS: bounded termination of a suspended child")

        // A silent or trickling helper must hit one total deadline and see EOF.
        for trickle in [false, true] {
            let fake = try FakeHelper { _, _, fd in
                for _ in 0..<20 {
                    if trickle {
                        var byte: UInt8 = 32
                        if Darwin.write(fd, &byte, 1) <= 0 { break }
                    }
                    Thread.sleep(forTimeInterval: 0.02)
                }
                return false
            }
            let client = try HelperClient(path: fake.path, expectedUID: getuid())
            let start = ContinuousClock.now
            do {
                _ = try client.request("status", timeout: 0.1)
                fatalError("Unresponsive helper accepted")
            } catch {}
            precondition(start.duration(to: .now) < .seconds(1))
            do {
                _ = try client.request("stop")
                fatalError("Timed-out connection was reused")
            } catch {}
            fake.finish()
            precondition(fake.commands == ["status"])
        }
        print("PASS: silent/trickling helper deadline, disconnect and no stale connection reuse")

        for failStop in [false, true] {
            let root = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent(UUID().uuidString)
            try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
            defer { try? FileManager.default.removeItem(at: root) }
            let port = freePort()
            let settings = root.appendingPathComponent("settings.json")
            try JSONEncoder().encode(ProxySettings(port: port, lastEnabled: true)).write(to: settings)
            var running = false
            var retryStarts: [Bool] = []
            var networkReady = true
            var rejectFastOnce = false
            let edge = "rr2---sn-gvnuxaxjvh-3gg6.googlevideo.com"
            var exclusions = [edge: 2]
            var measurements = [edge: ["starts":5, "millis":321, "retries":2, "exclusions":1, "skips":1]]
            var events: [[String:Any]] = [["host": edge, "at": 1234567890123, "kind": "skip", "remaining": 2]]
            let fake = try FakeHelper { command, request, fd in
                if command == "start" {
                    let retry = (request["node"] as? [String: Any])?["fastConnectRetry"] as? Bool ?? false
                    retryStarts.append(retry)
                    if retry && rejectFastOnce {
                        rejectFastOnce = false
                        running = false
                        FakeHelper.send(fd, running: false, ok: false, port: Int(port))
                        return true
                    }
                    running = true
                }
                if command == "stop" { running = false }
                if command == "clearYoutubeHistory" {
                    precondition(request["host"] == nil)
                    events = []
                }
                if command == "clearYoutubeStatistics" {
                    precondition(request["host"] == nil)
                    measurements = [:]
                    events.append(["host": "", "at": 1234567890124, "kind": "statsReset", "remaining": 0])
                }
                if command == "restoreYoutube" {
                    precondition(request["host"] as? String == edge)
                    exclusions.removeValue(forKey: edge)
                }
                if command == "network" {
                    FakeHelper.send(fd, running: running, ok: networkReady, port: Int(port))
                    return true
                }
                // A failed previous worker is a valid authenticated status, not a missing helper.
                FakeHelper.send(fd, running: running, ok: (command != "status" || running) && !(failStop && command == "stop"), port: Int(port), youtubeExclusions: running ? exclusions : nil, youtubeStatus: running ? ["events": events, "recorded": [edge: 1234567890999], "session": 1234567890000, "network":"0123456789abcdef01234567", "stats":measurements] : nil)
                if failStop && command == "stop" { return false }
                return true
            }
            let service = ProxyService(settingsURL: settings, profile: { Data("{}".utf8) }, checkTunnel: {},
                clientFactory: { try HelperClient(path: fake.path, expectedUID: getuid()) })
            let started = await service.resume()
            precondition(started.running, "Recovery rejected a helper reporting the previous worker's failure")
            if !failStop {
                let listed = await service.refresh()
                precondition(listed.youtubeExclusions == [edge: 2])
                precondition(listed.youtubeStatus?.events.first?.kind == "skip")
                precondition(listed.youtubeStatus?.stats?[edge]?.millis == 321)
                precondition(listed.youtubeStatus?.recorded[edge] == 1234567890999)
                let live = try await service.liveCaches()
                let report = String(decoding: try JSONEncoder().encode(live), as: UTF8.self)
                precondition(live.exclusions[edge] == 2 && live.stats[edge]?.millis == 321)
                precondition(!report.contains("0123456789abcdef01234567") && !report.contains("network"))
                let cleared = try await service.youtube(.clearHistory)
                precondition(cleared.youtubeStatus?.events.isEmpty == true && cleared.youtubeExclusions == [edge:2])
                precondition(cleared.youtubeStatus?.stats?[edge]?.millis == 321)
                let reset = try await service.youtube(.clearStatistics)
                precondition(reset.youtubeStatus?.events.first?.kind == "statsReset")
                precondition(reset.youtubeExclusions == [edge: 2])
                precondition(reset.youtubeStatus?.stats?.isEmpty == true)
                let restored = try await service.youtube(.restore(edge))
                precondition(restored.running && restored.youtubeExclusions.isEmpty)
                precondition(fake.commands.filter { $0 == "start" }.count == 1)
                let recovered = await service.networkDidWake()!
                precondition(recovered.running)
                precondition(fake.commands.filter { $0 == "start" }.count == 2, "Wake did not restart a live-but-stale worker")
                precondition(!recovered.fastRetry, "Existing settings must default to off")
                _ = await service.refresh()
                precondition(retryStarts.count == 2, "Timer repeated wake recovery")
                networkReady = false
                let beforeWake = fake.commands.count
                let waiting = await service.networkDidWake()!
                precondition(waiting.enabled && Array(fake.commands.dropFirst(beforeWake)) == ["network"])
                networkReady = true
                let online = await service.refresh()
                precondition(online.running && online.error == nil && retryStarts.count == 3)
                let deferred = await service.networkDidWake(busy: true)
                precondition(deferred == nil && retryStarts.count == 3)
                _ = await service.refresh()
                precondition(retryStarts.count == 4)
                let enabledRetry = await service.setFastRetry(true)
                precondition(enabledRetry.running && enabledRetry.fastRetry && retryStarts.last == true)
                let savedRetry = try JSONDecoder().decode(ProxySettings.self, from: Data(contentsOf: settings))
                precondition(savedRetry.fastRetry == true)
                let disabledRetry = await service.setFastRetry(false)
                precondition(disabledRetry.running && !disabledRetry.fastRetry && retryStarts.last == false)
                rejectFastOnce = true
                let rolledBack = await service.setFastRetry(true)
                precondition(rolledBack.running && !rolledBack.fastRetry && rolledBack.error != nil)
                precondition(Array(retryStarts.suffix(2)) == [true, false], "Failed option must restore prior connection")
            }
            let stopped = await service.setEnabled(false)
            precondition(!stopped.enabled)
            if failStop { precondition(stopped.error != nil, "Stop failure was not surfaced") }
            let persisted = try JSONDecoder().decode(ProxySettings.self, from: Data(contentsOf: settings))
            precondition(!persisted.lastEnabled)
            let starts = fake.commands.filter { $0 == "start" }.count
            let disabledWake = await service.networkDidWake()
            precondition(disabledWake == nil)
            _ = await service.refresh()
            precondition(fake.commands.filter { $0 == "start" }.count == starts, "Disabled proxy restarted after wake")
            let offlineOption = await service.setFastRetry(true)
            precondition(offlineOption.fastRetry && !offlineOption.enabled)
            precondition(fake.commands.filter { $0 == "start" }.count == starts, "Changing an option while off must not start VPN")
            let reloaded = ProxyService(settingsURL: settings)
            let savedState = await reloaded.state()
            precondition(savedState.fastRetry && !savedState.enabled)
            await service.shutdown()
            fake.finish()
        }
        print("PASS: failed-status reconnect, wake restart, persisted disable and no restart after disable")
    }
}
