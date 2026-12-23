import Foundation
import Observation
import RustketCore
import RustketKit
import os

/// Makes the app model over the real core.
enum CoreFactory {
    @MainActor
    static func make(log: @escaping @Sendable (String) -> Void) throws -> AppModel {
        try AppModel(log: log) {
            try Rustket.withAppleKeychain(dirs: try HostFolders.make(), accessGroup: nil)
        }
    }
}

/// The start of the process: the app model, or the sentence why there is none.
@MainActor
@Observable
final class Launch {
    enum State {
        case running(AppModel)
        case failed(LocalizedText)
    }

    private(set) var state: State
    private(set) var retries = 0
    let texts: Texts

    @ObservationIgnored private let log: @Sendable (String) -> Void
    @ObservationIgnored private var network: NetworkWatch?

    init() {
        LogForwarder.installOnce()
        let logger = Logger(subsystem: LogForwarder.subsystem, category: "app")
        let log: @Sendable (String) -> Void = { logger.info("\($0, privacy: .public)") }
        self.log = log
        let state = Self.start(log)
        self.state = state
        var language = AppLanguage.system
        if case .running(let app) = state { language = app.settings.language }
        texts = Texts(
            directory: KitFiles.strings,
            language: TextLanguage.choose(setting: language, preferred: Locale.preferredLanguages), log: log)
        watchNetwork()
    }

    func retry() {
        guard case .failed = state else { return }
        state = Self.start(log)
        retries += 1
        watchNetwork()
    }

    /// As long as there is a core.
    private func watchNetwork() {
        if case .running(let app) = state { network = NetworkWatch(app: app, log: log) } else { network = nil }
    }

    private static func start(_ log: @escaping @Sendable (String) -> Void) -> State {
        do {
            let app = try CoreFactory.make(log: log)
            app.launch()
            #if DEBUG
                LaunchOptions.current.apply(to: app)
            #endif
            return .running(app)
        } catch {
            log("no core: \(type(of: error))")
            return .failed(L10n.mobile_app_start_failed(error: Sentences.text(error)))
        }
    }
}
