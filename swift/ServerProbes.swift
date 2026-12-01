import Foundation
import Combine

enum ServerProbeResult: Equatable {
    case checking
    case success(Int)
    case failure(String)
}

// Each measurement blocks while its helper runs. Keep those waits off Swift's
// cooperative executor and limit how many Xray processes run at once.
enum ServerProbeQueue {
    private static let workers: OperationQueue = {
        let queue = OperationQueue()
        queue.name = "V2DPI server probes"
        queue.qualityOfService = .userInitiated
        queue.maxConcurrentOperationCount = 4
        return queue
    }()

    static func run(_ measure: @escaping @Sendable (Progress) throws -> Int) async throws -> Int {
        let progress = Progress(totalUnitCount: 1)
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { completion in
                workers.addOperation {
                    completion.resume(with: Result {
                        guard !progress.isCancelled else { throw CancellationError() }
                        return try measure(progress)
                    })
                }
            }
        } onCancel: {
            progress.cancel()
        }
    }
}

@MainActor
final class ServerProbes: ObservableObject {
    @Published private(set) var results: [String: ServerProbeResult] = [:]
    var isChecking: Bool { results.values.contains(.checking) }

    private var fastRetry = false

    private var jobs: [String: Task<Void, Never>] = [:]
    private var profiles: [String: Data] = [:]
    private let measure: @Sendable (ProxyServer, Bool) async throws -> Int

    init(measure: @escaping @Sendable (ProxyServer, Bool) async throws -> Int = { server, fastRetry in
        try await ServerProbeQueue.run { progress in
            try VLESSProfile.measure(server, fastRetry: fastRetry, isCancelled: { progress.isCancelled })
        }
    }) {
        self.measure = measure
    }

    func setFastRetry(_ enabled: Bool) {
        guard fastRetry != enabled else { return }
        cancelAll()
        results.removeAll()
        fastRetry = enabled
    }

    func check(_ server: ProxyServer) {
        guard jobs[server.id] == nil else { return }
        profiles[server.id] = server.outbound
        results[server.id] = .checking
        jobs[server.id] = Task { [weak self, measure, fastRetry] in
            let result: ServerProbeResult
            do { result = .success(try await measure(server, fastRetry)) }
            catch { result = .failure(error.localizedDescription) }
            guard !Task.isCancelled, let self else { return }
            self.jobs[server.id] = nil
            self.results[server.id] = result
        }
    }

    func checkAll(_ servers: [ProxyServer]) {
        for server in servers { check(server) }
    }

    func reconcile(_ servers: [ProxyServer]) {
        let current = Dictionary(uniqueKeysWithValues: servers.map { ($0.id, $0.outbound) })
        for id in Array(profiles.keys) where profiles[id] != current[id] {
            jobs.removeValue(forKey: id)?.cancel()
            results[id] = nil
            profiles[id] = nil
        }
    }

    func cancelAll() {
        for task in jobs.values { task.cancel() }
        jobs.removeAll()
        results = results.filter { $0.value != .checking }
    }

    func shutdown() async {
        let tasks = Array(jobs.values)
        cancelAll()
        for task in tasks { await task.value }
    }

    deinit { for task in jobs.values { task.cancel() } }
}
