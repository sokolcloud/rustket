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
        }

        @MainActor
        func apply(to app: AppModel) {
            if still { UIView.setAnimationsEnabled(false) }
            if adds { app.openAddServer() }
        }
    }
#endif
