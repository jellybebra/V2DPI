import CryptoKit
import Darwin
import Foundation

// Only the portable document crosses the socket. In particular there are no
// server objects, WireGuard credentials, subscriptions or network identifiers.
struct LiveDraft: Codable, Sendable {
    let base: String
    var document: EditableProfileConfiguration

    init(_ configuration: ProfileConfiguration, networkKey: String) throws {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        let data = try encoder.encode(configuration) + Data(networkKey.utf8)
        base = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
        document = try EditableProfileConfiguration(configuration)
    }

    func candidate(for saved: ProfileConfiguration, networkKey: String) throws -> ProfileConfiguration {
        let original = try LiveDraft(saved, networkKey: networkKey)
        guard base == original.base else { throw ProxyError("Профиль изменился. Повторите live export") }
        guard saved.selection.custom != nil, saved.selection.networkProfiles?.isEmpty != false,
              document.name == original.document.name, document.fastRetry == original.document.fastRetry,
              document.telegramWsFallback == original.document.telegramWsFallback else {
            throw ProxyError("Для пробы можно менять только правила текущего профиля")
        }
        let next = try document.updating(saved)
        for exit in ["vless", "warp", "wireguard"] {
            guard next.selection.custom?.usesExit(exit) == saved.selection.custom?.usesExit(exit) else {
                throw ProxyError("Проба не может менять набор подключений")
            }
        }
        try NetworkRuleProfile.validate(next.selection)
        return next
    }
}

struct LiveRequest: Decodable, Sendable {
    enum Command: String, Decodable, Sendable { case status, caches, export, apply, rollback, trial = "try" }
    let command: Command
    let seconds: Int?
    let id: UUID?
    let draft: LiveDraft?
}

struct LiveTrial: Sendable {
    let id = UUID()
    let deadline: ContinuousClock.Instant
    let networkKey: String
}

struct LiveStatus: Encodable, Sendable {
    let running: Bool
    let builtIn: Bool
    let youtube: String?
    let catalogRevision: UInt64
    let matchesCatalog: Bool
    let trialId: UUID?
    let remainingSeconds: Int64?
}

struct LiveCaches: Encodable, Sendable {
    let session: Int64?
    let exclusions: [String:Int]
    let stats: [String:YouTubeStatus.Measurements]
    let events: [YouTubeStatus.Event]
}

// One bounded request per connection. Only the user's running tray listens,
// after the normal singleton check. Never expose a TCP port or proxy helper RPCs.
final class LiveProfileServer {
    typealias Handler = @MainActor @Sendable (LiveRequest) async throws -> Data
    private let source: DispatchSourceRead
    private static let limit = 1_200_000

    init(directory: URL, handle: @escaping Handler) throws {
        let path = directory.appendingPathComponent("live.sock").path
        let bytes = Array(path.utf8CString)
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
        guard bytes.count <= MemoryLayout.size(ofValue: address.sun_path) else { throw POSIXError(.ENAMETOOLONG) }
        withUnsafeMutableBytes(of: &address.sun_path) { target in
            bytes.withUnsafeBytes { target.copyBytes(from: $0) }
        }
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true,
                                                attributes: [.posixPermissions: 0o700])
        var info = stat()
        guard lstat(directory.path, &info) == 0, info.st_uid == geteuid(),
              info.st_mode & S_IFMT == S_IFDIR, info.st_mode & 0o022 == 0 else { throw POSIXError(.EACCES) }
        let fd = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { throw POSIXError(.EMFILE) }
        var bound = false, started = false
        defer {
            if !started {
                Darwin.close(fd)
                if bound { unlink(path) }
            }
        }
        guard fcntl(fd, F_SETFD, FD_CLOEXEC) == 0, fcntl(fd, F_SETFL, O_NONBLOCK) == 0 else {
            throw POSIXError(.EIO)
        }
        let length = socklen_t(MemoryLayout<sockaddr_un>.size)
        try withUnsafePointer(to: &address) { ptr in
            try ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { addr in
                if lstat(path, &info) == 0 {
                    guard info.st_uid == geteuid(), info.st_mode & S_IFMT == S_IFSOCK,
                          Darwin.connect(fd, addr, length) != 0, errno == ECONNREFUSED,
                          unlink(path) == 0 else { throw POSIXError(.EADDRINUSE) }
                }
                guard Darwin.bind(fd, addr, length) == 0 else { throw POSIXError(.EADDRINUSE) }
            }
        }
        bound = true
        guard chmod(path, 0o600) == 0, listen(fd, 4) == 0, lstat(path, &info) == 0 else { throw POSIXError(.EACCES) }
        let inode = info.st_ino, slots = DispatchSemaphore(value: 2)
        source = DispatchSource.makeReadSource(fileDescriptor: fd, queue: DispatchQueue(label: "V2DPI.live"))
        source.setCancelHandler {
            Darwin.close(fd)
            var current = stat()
            if lstat(path, &current) == 0, current.st_ino == inode { unlink(path) }
        }
        source.setEventHandler {
            let client = accept(fd, nil, nil)
            guard client >= 0 else { return }
            var uid = uid_t.max, gid = gid_t.max
            guard getpeereid(client, &uid, &gid) == 0, uid == geteuid(),
                  fcntl(client, F_SETFD, FD_CLOEXEC) == 0, fcntl(client, F_SETFL, 0) == 0,
                  slots.wait(timeout: .now()) == .success else { Darwin.close(client); return }
            Task.detached(priority: .utility) {
                defer { Darwin.close(client); slots.signal() }
                await Self.respond(client, handle: handle)
            }
        }
        source.resume()
        started = true
    }

    deinit { source.cancel() }

    private static func readRequest(_ fd: Int32) throws -> LiveRequest {
        let until = ContinuousClock.now.advanced(by: .seconds(5))
        var bytes = Data(), buffer = [UInt8](repeating: 0, count: 16_384)
        while ContinuousClock.now < until {
            let n = Darwin.read(fd, &buffer, buffer.count)
            if n == 0 {
                guard let request = try? JSONDecoder().decode(LiveRequest.self, from: bytes) else {
                    throw ProxyError("Некорректный запрос live")
                }
                return request
            }
            if n < 0 && errno == EINTR { continue }
            guard n > 0, bytes.count + n <= limit else { throw ProxyError("Ошибка чтения запроса live") }
            bytes.append(contentsOf: buffer.prefix(n))
        }
        throw POSIXError(.ETIMEDOUT)
    }

    private static func respond(_ fd: Int32, handle: Handler) async {
        var flag: Int32 = 1, duration = timeval(tv_sec: 5, tv_usec: 0)
        guard setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &flag, socklen_t(MemoryLayout<Int32>.size)) == 0,
              setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &duration, socklen_t(MemoryLayout<timeval>.size)) == 0,
              setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &duration, socklen_t(MemoryLayout<timeval>.size)) == 0 else { return }
        let data: Data
        do {
            let result = try await handle(readRequest(fd))
            guard result.count <= limit else { throw ProxyError("Слишком большой профиль") }
            data = result
        } catch { data = (try? JSONEncoder().encode(["error": error.localizedDescription])) ?? Data() }
        data.withUnsafeBytes { bytes in
            var sent = 0
            while sent < bytes.count {
                let n = Darwin.write(fd, bytes.baseAddress!.advanced(by: sent), bytes.count - sent)
                if n < 0 && errno == EINTR { continue }
                guard n > 0 else { break }
                sent += n
            }
        }
    }
}
