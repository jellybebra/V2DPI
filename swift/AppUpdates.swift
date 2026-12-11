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

final class UpdateJob: @unchecked Sendable {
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
    func run(_ program: URL, _ arguments: [String],
             onProgress: (@Sendable (DownloadProgress) -> Void)? = nil) throws -> String {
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
        let reader = output.fileHandleForReading
        var bytes = Data()
        if let onProgress {
            var pending = Data()
            while true {
                let chunk = reader.availableData
                pending.append(chunk)
                while let end = pending.firstIndex(of: 10) {
                    let line = pending.prefix(upTo: end)
                    if let progress = DownloadProgress(line: String(decoding: line, as: UTF8.self)) {
                        onProgress(progress)
                    } else if bytes.count < 4096 {
                        bytes.append(line.prefix(4096 - bytes.count))
                        bytes.append(10)
                    }
                    pending.removeSubrange(...end)
                }
                if chunk.isEmpty { bytes.append(pending.prefix(max(0, 4096 - bytes.count))); break }
            }
        } else {
            bytes = reader.readDataToEndOfFile()
        }
        process.waitUntilExit()
        let text = String(decoding: bytes.prefix(4096), as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
        guard process.terminationStatus == 0 else {
            throw ProxyError(text.isEmpty ? "Не удалось проверить или подготовить обновление" : text)
        }
        return text
    }

    func stage(_ version: String, app: URL, updater: URL,
               onProgress: @escaping @Sendable (DownloadProgress) -> Void) throws -> StagedAppUpdate {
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
            let reuse = directory.appendingPathComponent("reuse", isDirectory: true)
            let engines = ["sing-box", "xray"]
            let network = "Contents/Resources/network"
            // Copy before hashing. The app can be updated by another process while downloading.
            do {
                try files.createDirectory(at: reuse, withIntermediateDirectories: false)
                for name in engines {
                    try files.copyItem(at: app.appendingPathComponent(network).appendingPathComponent(name),
                                       to: reuse.appendingPathComponent(name))
                }
            } catch {
                try? files.removeItem(at: reuse)
            }
            let format = try run(updater, ["download-macos", version, archive.path, reuse.path], onProgress: onProgress)
            func unpack(compact: Bool) throws {
                onProgress(.verifying)
                try run(URL(fileURLWithPath: "/usr/bin/ditto"), ["-x", "-k", archive.path, directory.path])
                if compact {
                    for name in engines {
                        let file = staged.bundle.appendingPathComponent(network).appendingPathComponent(name)
                        try files.moveItem(at: reuse.appendingPathComponent(name), to: file)
                        try files.setAttributes([.posixPermissions: 0o755], ofItemAtPath: file.path)
                    }
                }
                try run(URL(fileURLWithPath: "/usr/bin/codesign"), ["--verify", "--deep", "--strict", staged.bundle.path])
            }
            do {
                try unpack(compact: format == "compact")
            } catch where format == "compact" {
                if files.fileExists(atPath: staged.bundle.path) { try files.removeItem(at: staged.bundle) }
                try files.removeItem(at: archive)
                try run(updater, ["download", version, archive.path, "--progress"], onProgress: onProgress)
                try unpack(compact: false)
            }
            try files.removeItem(at: archive)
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

enum DownloadProgress: Equatable, Sendable {
    case preparing, receiving(Int64, Int64), verifying, installing

    init?(line: String) {
        let fields = line.split(separator: " ")
        guard fields.count == 3, fields[0] == "progress",
              let received = Int64(fields[1]), let total = Int64(fields[2]),
              total > 0, total <= 1_073_741_824, (0...total).contains(received) else { return nil }
        self = .receiving(received, total)
    }

    var percent: Int? {
        guard case let .receiving(received, total) = self else { return nil }
        return Int(received * 100 / total)
    }

    var title: String {
        switch self {
        case .preparing: return "Подготовка загрузки…"
        case .receiving: return "Загрузка \(percent ?? 0) %"
        case .verifying: return "Проверка пакета…"
        case .installing: return "Установка обновления…"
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
    @Published private(set) var progress: DownloadProgress?
    var downloading: Bool { progress != nil }
    private let app: URL
    private var checking: UpdateJob?
    private var download: UpdateJob?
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
        guard checking == nil, !downloading, !stopping else { return }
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
        guard let version = availableVersion, !downloading, !stopping else { return }
        checking?.cancel()
        checking = nil
        checkStatus = .finished
        let job = UpdateJob()
        let app = self.app
        let updater = app.appendingPathComponent("Contents/MacOS/v2dpi-update")
        download = job
        progress = .preparing
        Task {
            let result = await Task.detached(priority: .utility) {
                try job.stage(version, app: app, updater: updater) { value in
                    DispatchQueue.main.async {
                        if self.download === job, !self.stopping { self.progress = value }
                    }
                }
            }.result
            // terminateLater runs a nested AppKit loop. Enter it outside the main
            // dispatch queue so shutdown tasks on the main actor can finish.
            RunLoop.main.perform {
                MainActor.assumeIsolated { self.finishDownload(result) }
            }
        }
    }

    private func finishDownload(_ result: Result<StagedAppUpdate, Error>) {
        defer { progress = nil }
        download = nil
        switch result {
        case .success(let staged):
            guard !stopping else { staged.discard(); return }
            do {
                progress = .installing
                try staged.install(over: app)
                do { try relaunchAfterExit() }
                catch {
                    // The exchange left the previous bundle in staging.
                    guard renamex_np(staged.bundle.path, app.path, UInt32(RENAME_SWAP)) == 0 else {
                        throw ProxyError("Обновление установлено. Откройте V2DPI вручную для перезапуска.")
                    }
                    throw error
                }
                staged.discard()
                NSApp.terminate(nil)
            } catch {
                staged.discard()
                alert(error.localizedDescription)
            }
        case .failure(let error):
            guard !stopping else { return }
            checkStatus = .failed(error.localizedDescription)
            alert(error.localizedDescription)
        }
    }

    func stopChecking() {
        stopping = true
        timer?.invalidate()
        checking?.cancel()
        download?.cancel()
    }

    private func relaunchAfterExit() throws {
        let open = Process()
        open.executableURL = URL(fileURLWithPath: "/bin/sh")
        open.arguments = ["-c",
            "while kill -0 \"$1\" 2>/dev/null; do /bin/sleep 0.2; done; exec /usr/bin/open -n \"$2\"",
            "V2DPI", String(ProcessInfo.processInfo.processIdentifier), app.path]
        try open.run()
    }

    private func alert(_ message: String) {
        let alert = NSAlert()
        alert.messageText = "Обновление V2DPI"
        alert.informativeText = message
        NSApp.activate(ignoringOtherApps: true)
        alert.runModal()
    }
}
