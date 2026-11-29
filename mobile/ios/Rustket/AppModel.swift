import Foundation
import Observation
import os

/// Owns the Rust facade and publishes what the screen shows.
@MainActor
@Observable
final class AppModel {
    let appVersion: String
    let helloText: String
    let ffiVersionText: String

    private(set) var setupError: String?
    private(set) var secretsBackend: SecretsBackend?
    private(set) var secretsError: String?
    private(set) var connectionStates: [ConnectionState] = []
    private(set) var pingResult: String?
    private(set) var isPinging = false

    @ObservationIgnored private var facade: Rustket?
    @ObservationIgnored private var stateTask: Task<Void, Never>?

    init() {
        appVersion = AppModel.bundleVersion()
        helloText = hello(name: "iOS")
        ffiVersionText = ffiVersion()

        LogForwarder.installOnce()

        do {
            let dirs = try AppModel.makeHostDirs()
            let facade = try Rustket.withAppleKeychain(dirs: dirs, accessGroup: nil)
            let (states, continuation) = AsyncStream.makeStream(of: ConnectionState.self)
            facade.setConnectionListener(listener: ConnectionRelay(continuation: continuation))
            self.facade = facade
            stateTask = Task { [weak self] in
                for await state in states {
                    self?.connectionStates.append(state)
                }
            }
            Task { [weak self] in
                await self?.loadSecretsStatus()
            }
        } catch {
            setupError = String(describing: error)
        }
    }

    func ping() async {
        guard let facade, !isPinging else { return }
        isPinging = true
        connectionStates = []
        pingResult = nil
        do {
            pingResult = try await facade.ping(delayMs: 500)
        } catch {
            pingResult = "error: \(error)"
        }
        isPinging = false
    }

    private func loadSecretsStatus() async {
        guard let facade else { return }
        do {
            secretsBackend = try await facade.secretsStatus().backend
        } catch {
            secretsError = String(describing: error)
        }
    }

    /// config_dir and data_dir: <Application Support>/rustket; cache_dir: <Caches>/rustket.
    nonisolated static func makeHostDirs() throws -> HostDirs {
        let fileManager = FileManager.default
        let support = try fileManager.url(
            for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true
        ).appendingPathComponent("rustket", isDirectory: true)
        let caches = try fileManager.url(
            for: .cachesDirectory, in: .userDomainMask, appropriateFor: nil, create: true
        ).appendingPathComponent("rustket", isDirectory: true)
        try fileManager.createDirectory(at: support, withIntermediateDirectories: true)
        try fileManager.createDirectory(at: caches, withIntermediateDirectories: true)
        return HostDirs(configDir: support.path, dataDir: support.path, cacheDir: caches.path)
    }

    private nonisolated static func bundleVersion() -> String {
        let info = Bundle.main.infoDictionary ?? [:]
        let version = info["CFBundleShortVersionString"] as? String ?? "?"
        let build = info["CFBundleVersion"] as? String ?? "?"
        return "\(version) (\(build))"
    }
}

/// Called on Rust's runtime threads: only enqueues, the model consumes the
/// stream on the main actor in call order.
final class ConnectionRelay: ConnectionListener {
    private let continuation: AsyncStream<ConnectionState>.Continuation

    init(continuation: AsyncStream<ConnectionState>.Continuation) {
        self.continuation = continuation
    }

    func onConnectionState(state: ConnectionState) throws {
        continuation.yield(state)
    }
}

/// Forwards Rust's tracing events to the unified log.
final class LogForwarder: LogSink {
    private let subsystem: String

    init(subsystem: String) {
        self.subsystem = subsystem
    }

    /// Installs the sink for the whole process; only the first call has effect.
    @MainActor
    static func installOnce() {
        guard !installed else { return }
        installed = true
        let subsystem = Bundle.main.bundleIdentifier ?? "io.github.sokolcloud.rustket"
        #if DEBUG
        let maxLevel = LogLevel.debug
        #else
        let maxLevel = LogLevel.info
        #endif
        do {
            try setLogSink(sink: LogForwarder(subsystem: subsystem), maxLevel: maxLevel)
        } catch {
            Logger(subsystem: subsystem, category: "app").error(
                "log sink not installed: \(String(describing: error), privacy: .public)")
        }
    }

    @MainActor private static var installed = false

    func log(level: LogLevel, target: String, message: String) throws {
        let logger = Logger(subsystem: subsystem, category: target)
        // The Rust side keeps secrets and message bodies out of info and above;
        // debug and trace may carry them, so those stay private.
        switch level {
        case .error:
            logger.error("\(message, privacy: .public)")
        case .warn:
            logger.warning("\(message, privacy: .public)")
        case .info:
            logger.info("\(message, privacy: .public)")
        case .debug:
            logger.debug("\(message, privacy: .private)")
        case .trace:
            logger.trace("\(message, privacy: .private)")
        }
    }
}
