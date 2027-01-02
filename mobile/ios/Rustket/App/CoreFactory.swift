import Foundation
import Observation
import RustketCore
import RustketKit
import os

/// Makes the app model over the real core. `pictures`: loaders of its own.
enum CoreFactory {
    @MainActor
    static func make(pictures: PictureLoaders, log: @escaping @Sendable (String) -> Void) throws -> AppModel {
        let dirs = try HostFolders.make()
        let pushName = PushEnvironment.name(
            bundle: Bundle.main.bundleIdentifier,
            word: Bundle.main.object(forInfoDictionaryKey: "RustketPushEnvironment") as? String)
        if pushName == nil { log("notifications: not in this build") }
        return try AppModel(
            log: log, window: BrowserSession(), pictures: pictures.avatars, messagePictures: pictures.messages,
            emojiPictures: pictures.emoji, sendingTime: SystemTime(),
            texts: HostFolders.texts(dirs), cleaner: PlaceCleaner.cleaner, sound: PhoneSound(), push: push,
            pushName: pushName
        ) {
            let rustket = try Rustket.withAppleKeychain(dirs: dirs, accessGroup: nil)
            if ownsKeychain { rustket.cleanFirstStart() }
            return rustket
        }
    }

    /// Nil: this app gets no notifications, whatever its build can.
    @MainActor
    private static var push: (any PushPlatform)? {
        #if DEBUG
            return LaunchOptions.current.push(PushCenter.shared)
        #else
            return PushCenter.shared
        #endif
    }

    /// The keychain keeps the entries of a deleted app, and the first start deletes them. Never that
    /// of an app with folders of its own: it uses the same keychain, and its first start would sign
    /// out the real one.
    private static var ownsKeychain: Bool {
        #if DEBUG
            return LaunchOptions.current.root == nil
        #else
            return true
        #endif
    }
}

/// The start of the process: the app model, or the sentence why there is none.
@MainActor
@Observable
final class Launch {
    enum State {
        case running(AppModel, PictureLoaders)
        case failed(LocalizedText)
        /// The host of tests, which make their own.
        case withoutCore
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
        if case .running(let app, _) = state { language = app.settings.language }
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
        if case .running(let app, _) = state { network = NetworkWatch(app: app, log: log) } else { network = nil }
    }

    private static func start(_ log: @escaping @Sendable (String) -> Void) -> State {
        #if DEBUG
            if LaunchOptions.current.withoutCore { return .withoutCore }
        #endif
        Task.detached { ChosenFiles.sweep() }
        do {
            let pictures = PictureLoaders()
            let app = try CoreFactory.make(pictures: pictures, log: log)
            app.launch()
            #if DEBUG
                LaunchOptions.current.apply(to: app)
            #endif
            return .running(app, pictures)
        } catch {
            log("no core: \(type(of: error))")
            return .failed(L10n.mobile_app_start_failed(error: Sentences.text(error)))
        }
    }
}
