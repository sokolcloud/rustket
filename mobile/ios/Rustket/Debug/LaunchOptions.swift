#if DEBUG
    import RustketKit
    import UIKit

    /// Switches for the tests, from the environment. No name with this prefix may stand outside
    /// this file: a release build is searched for it.
    struct LaunchOptions: Sendable {
        static let current = LaunchOptions(ProcessInfo.processInfo.environment)

        /// `RUSTKET_UI_STATE`: a folder of its own for the app's files. A new name is a fresh
        /// install, the same name a restart.
        let root: URL?
        /// `RUSTKET_UI_STILL`: no animations.
        let still: Bool
        /// `RUSTKET_UI_ADD`: "Add a workspace" is open from the start.
        let adds: Bool
        /// `RUSTKET_UI_NO_CORE`: the app is only the host of tests and makes no core.
        let withoutCore: Bool
        /// `RUSTKET_UI_NOW`: the clock of the rows' times stands still at this ISO time, their zone is UTC.
        let now: Date?
        /// `RUSTKET_UI_MEMORY`: the rooms say that the keychain cannot be used.
        let inMemory: Bool
        /// `RUSTKET_UI_BACKGROUND`: the end of the work on the way to the background is told by a Darwin
        /// notification.
        let tellsBackground: Bool
        /// `RUSTKET_UI_FRAMES`: a file that gets what a room's list shows in every frame, by `FrameFile`.
        let frames: URL?
        /// `RUSTKET_UI_TOUCHES`: a file that gets the place of every finger that comes down, by `TouchFile`.
        let touches: URL?

        init(_ environment: [String: String]) {
            let name = environment["RUSTKET_UI_STATE"].map { $0.filter { $0.isLetter || $0.isNumber || $0 == "-" } }
            root = name.flatMap { name in
                name.isEmpty
                    ? nil
                    : FileManager.default.temporaryDirectory
                        .appendingPathComponent("rustket-ui", isDirectory: true)
                        .appendingPathComponent(name, isDirectory: true)
            }
            still = environment["RUSTKET_UI_STILL"] == "1"
            adds = environment["RUSTKET_UI_ADD"] == "1"
            withoutCore = environment["RUSTKET_UI_NO_CORE"] == "1"
            now = environment["RUSTKET_UI_NOW"].flatMap { try? Date($0, strategy: .iso8601) }
            inMemory = environment["RUSTKET_UI_MEMORY"] == "1"
            tellsBackground = environment["RUSTKET_UI_BACKGROUND"] == "1"
            frames = environment["RUSTKET_UI_FRAMES"].map { URL(fileURLWithPath: $0) }
            touches = environment["RUSTKET_UI_TOUCHES"].map { URL(fileURLWithPath: $0) }
        }

        @MainActor
        func apply(to app: AppModel) {
            if still { UIView.setAnimationsEnabled(false) }
            if adds { app.openAddServer() }
            TouchFile.current?.start()
        }

        /// All that had to be saved is saved: the process may end.
        func backgroundDone() {
            guard tellsBackground else { return }
            CFNotificationCenterPostNotification(
                CFNotificationCenterGetDarwinNotifyCenter(),
                CFNotificationName("io.github.sokolcloud.rustket.ui.background-done" as CFString), nil, nil, true)
        }
    }
#endif
