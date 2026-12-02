import AppKit
import Combine
import Darwin

// ditto preserves the modes, symlinks and resource forks in the signed app bundle.
struct StagedAppUpdate: Sendable {
    let directory: URL
    let version: String
    let installedVersion: String
    var bundle: URL { directory.appendingPathComponent("V2DPI.app", isDirectory: true) }

    static func metadata(at app: URL) throws -> [String: Any] {
        let file = app.appendingPathComponent("Contents/Info.plist")
        guard let info = try PropertyListSerialization.propertyList(from: Data(contentsOf: file),
            options: [], format: nil) as? [String: Any] else { throw ProxyError("Повреждён Info.plist") }
        return info
    }

    func install(over app: URL) throws {
        let live = try Self.metadata(at: app)
        let staged = try Self.metadata(at: bundle)
        guard live["CFBundleShortVersionString"] as? String == installedVersion,
              live["CFBundleIdentifier"] as? String == "com.jellybebra.zapret-cudy",
              staged["CFBundleIdentifier"] as? String == "com.jellybebra.zapret-cudy",
              staged["CFBundleShortVersionString"] as? String == version else {
            throw ProxyError("Установленная версия изменилась или пакет не подходит для V2DPI")
        }
        // Same-volume exchange. A failed update leaves the original bundle at its old path.
        guard renamex_np(bundle.path, app.path, UInt32(RENAME_SWAP)) == 0 else {
            throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno))
        }
    }

    func discard() { try? FileManager.default.removeItem(at: directory) }
}

private final class UpdateJob: @unchecked Sendable {
    private let lock = NSLock()
    private var cancelled = false
    private var child: Process?

    func cancel() {
        lock.withLock {
            cancelled = true
            if let child, child.isRunning { kill(child.processIdentifier, SIGTERM) }
        }
    }

    @discardableResult
    func run(_ program: URL, _ arguments: [String]) throws -> String {
        let process = Process(), output = Pipe()
        process.executableURL = program
        process.arguments = arguments
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = output
        process.standardError = output
        try lock.withLock {
            if cancelled { throw CancellationError() }
            try process.run()
            child = process
        }
        defer { lock.withLock { child = nil } }
        let bytes = output.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        let text = String(decoding: bytes.prefix(4096), as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
        guard process.terminationStatus == 0 else {
            throw ProxyError(text.isEmpty ? "Не удалось проверить или подготовить обновление" : text)
        }
        return text
    }

    func stage(_ version: String, app: URL, updater: URL) throws -> StagedAppUpdate {
        let files = FileManager.default
        guard files.isWritableFile(atPath: app.deletingLastPathComponent().path) else {
            throw ProxyError("Для автообновления перенесите V2DPI в доступную для записи папку «Программы».")
        }
        let info = try StagedAppUpdate.metadata(at: app)
        guard let previous = info["CFBundleShortVersionString"] as? String else { throw ProxyError("Не найдена версия V2DPI") }
        let directory = try files.url(for: .itemReplacementDirectory, in: .userDomainMask,
                                      appropriateFor: app, create: true)
        let staged = StagedAppUpdate(directory: directory, version: version, installedVersion: previous)
        do {
            let archive = directory.appendingPathComponent("update.zip")
            try run(updater, ["download", version, archive.path])
            try run(URL(fileURLWithPath: "/usr/bin/ditto"), ["-x", "-k", archive.path, directory.path])
            try files.removeItem(at: archive)
            try run(URL(fileURLWithPath: "/usr/bin/codesign"), ["--verify", "--deep", "--strict", staged.bundle.path])
            guard (try StagedAppUpdate.metadata(at: staged.bundle))["CFBundleShortVersionString"] as? String == version else {
                throw ProxyError("Версия проверенного пакета не совпадает с релизом")
            }
            return staged
        } catch {
            staged.discard()
            throw error
        }
    }
}

@MainActor
final class AppUpdates: ObservableObject {
    enum CheckStatus: Equatable {
        case idle, checking, finished, failed(String)
    }

    let installedVersion: String?
    @Published private(set) var checkStatus: CheckStatus = .idle
    @Published private(set) var availableVersion: String?
    @Published private(set) var downloading = false
    private let app: URL
    private var checking: UpdateJob?
    private var download: UpdateJob?
    private var requestedRestart: StagedAppUpdate?
    private var timer: Timer?
    private var stopping = false

    init(app: URL = Bundle.main.bundleURL) {
        self.app = app
        installedVersion = (try? StagedAppUpdate.metadata(at: app))?["CFBundleShortVersionString"] as? String
    }

    func start() {
        check()
        timer = Timer.scheduledTimer(withTimeInterval: 6 * 60 * 60, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.check() }
        }
    }

    // A scheduled check reads signed release metadata only.
    func check() {
        guard checking == nil, download == nil, !stopping else { return }
        let updater = app.appendingPathComponent("Contents/MacOS/v2dpi-update")
        let job = UpdateJob()
        checking = job
        checkStatus = .checking
        Task {
            let result = await Task.detached(priority: .utility) { try job.run(updater, ["check"]) }.result
            guard checking === job else { return }
            checking = nil
            guard !stopping else { return }
            switch result {
            case .success(let version):
                availableVersion = version.isEmpty ? nil : version
                checkStatus = .finished
            case .failure(let error):
                checkStatus = .failed(error.localizedDescription)
            }
        }
    }

    func activate() {
        guard let version = availableVersion, download == nil, !stopping else { return }
        checking?.cancel()
        checking = nil
        checkStatus = .finished
        let job = UpdateJob()
        let app = self.app
        let updater = app.appendingPathComponent("Contents/MacOS/v2dpi-update")
        download = job
        downloading = true
        Task {
            let result = await Task.detached(priority: .utility) {
                try job.stage(version, app: app, updater: updater)
            }.result
            // terminateLater runs a nested AppKit loop. Enter it outside the main
            // dispatch queue so shutdown tasks on the main actor can finish.
            RunLoop.main.perform {
                MainActor.assumeIsolated { self.finishDownload(result) }
            }
        }
    }

    private func finishDownload(_ result: Result<StagedAppUpdate, Error>) {
        defer { downloading = false }
        download = nil
        switch result {
        case .success(let staged):
            guard !stopping else { staged.discard(); return }
            requestedRestart = staged
            NSApp.terminate(nil)
        case .failure(let error):
            guard !stopping else { return }
            alert(error.localizedDescription)
            check()
        }
    }

    func stopChecking() {
        stopping = true
        timer?.invalidate()
        checking?.cancel()
        download?.cancel()
    }

    func finishRequestedRestart() {
        guard let staged = requestedRestart else { return }
        requestedRestart = nil
        defer { staged.discard() }
        do {
            try staged.install(over: app)
            let open = Process()
            open.executableURL = URL(fileURLWithPath: "/bin/sh")
            open.arguments = ["-c",
                "i=0; while [ \"$i\" -lt 120 ]; do kill -0 \"$1\" 2>/dev/null || exec /usr/bin/open -n \"$2\"; /bin/sleep 0.25; i=$((i+1)); done",
                "V2DPI", String(ProcessInfo.processInfo.processIdentifier), app.path]
            try open.run()
        } catch {
            alert("Не удалось завершить обновление. \(error.localizedDescription)")
        }
    }

    private func alert(_ message: String) {
        let alert = NSAlert()
        alert.messageText = "Обновление V2DPI"
        alert.informativeText = message
        NSApp.activate(ignoringOtherApps: true)
        alert.runModal()
    }
}
