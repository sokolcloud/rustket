import Foundation
import RustketCore
import RustketKit
import os

/// Forwards Rust's tracing events to the unified log.
final class LogForwarder: LogSink {
    static let subsystem = Bundle.main.bundleIdentifier ?? "io.github.sokolcloud.rustket"

    @MainActor private static var installed = false

    /// Installs the sink for the whole process; only the first call has effect.
    @MainActor
    static func installOnce() {
        guard !installed else { return }
        installed = true
        #if DEBUG
            let maxLevel = LogLevel.debug
        #else
            let maxLevel = LogLevel.info
        #endif
        do {
            try setLogSink(sink: LogForwarder(), maxLevel: maxLevel)
        } catch {
            Logger(subsystem: subsystem, category: "app")
                .error("log sink not installed: \(type(of: error), privacy: .public)")
        }
    }

    func log(level: LogLevel, target: String, message: String) throws {
        let logger = Logger(subsystem: Self.subsystem, category: target)
        // The Rust side keeps secrets and message bodies out of info and above; debug and trace may
        // carry them, so those stay private.
        switch level {
        case .error: logger.error("\(message, privacy: .public)")
        case .warn: logger.warning("\(message, privacy: .public)")
        case .info: logger.info("\(message, privacy: .public)")
        case .debug: logger.debug("\(message, privacy: .private)")
        case .trace: logger.trace("\(message, privacy: .private)")
        }
    }
}
