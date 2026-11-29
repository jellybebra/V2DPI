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
    @Published private(set) var title = "Проверить обновления…"
    @Published private(set) var busy = false
    private var ready: StagedAppUpdate?
    private var checking: UpdateJob?
    private var timer: Timer?
    private var restarting = false
    private var stopping = false

    func start() {
        check(manual: false)
        timer = Timer.scheduledTimer(withTimeInterval: 6 * 60 * 60, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.check(manual: false) }
        }
    }

    func activate() {
        if ready != nil {
            restarting = true
            NSApp.terminate(nil)
        } else { check(manual: true) }
    }

    private func check(manual: Bool) {
        guard checking == nil, ready == nil, !stopping else { return }
        let app = Bundle.main.bundleURL
        let updater = app.appendingPathComponent("Contents/MacOS/v2dpi-update")
        let job = UpdateJob()
        checking = job
        busy = true
        title = "Проверка обновлений…"
        Task {
            defer {
                checking = nil
                busy = false
                title = ready.map { "Перезапустить и обновить до \($0.version)" } ?? "Проверить обновления…"
            }
            do {
                let version = try await Task.detached(priority: .utility) { try job.run(updater, ["check"]) }.value
                guard !stopping else { return }
                if version.isEmpty {
                    if manual { alert("Установлена актуальная версия V2DPI") }
                    return
                }
                title = "Загрузка версии \(version)…"
                let staged = try await Task.detached(priority: .utility) { try job.stage(version, app: app, updater: updater) }.value
                if stopping { staged.discard() } else { ready = staged }
            } catch {
                if manual && !stopping { alert(error.localizedDescription) }
            }
        }
    }

    func stopChecking() {
        stopping = true
        timer?.invalidate()
        checking?.cancel()
    }

    // Called after the network session and probes have stopped. A normal quit
    // installs a prepared update without reopening the application.
    func installOnQuit() {
        guard let staged = ready else { return }
        defer { staged.discard() }
        do {
            let app = Bundle.main.bundleURL
            try staged.install(over: app)
            if restarting {
                let open = Process()
                open.executableURL = URL(fileURLWithPath: "/bin/sh")
                open.arguments = ["-c",
                    "i=0; while [ \"$i\" -lt 120 ]; do kill -0 \"$1\" 2>/dev/null || exec /usr/bin/open -n \"$2\"; /bin/sleep 0.25; i=$((i+1)); done",
                    "V2DPI", String(ProcessInfo.processInfo.processIdentifier), app.path]
                try open.run()
            }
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
