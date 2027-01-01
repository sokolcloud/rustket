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
        /// `RUSTKET_UI_CAPTURED`: the scene says that it is recorded, which nothing in a simulator makes it say.
        let isCaptured: Bool
        /// `RUSTKET_UI_BACKGROUND`: the end of the work on the way to the background is told by a Darwin
        /// notification.
        let tellsBackground: Bool
        /// `RUSTKET_UI_FRAMES`: a file that gets what a room's list shows in every frame, by `FrameFile`.
        let frames: URL?
        /// `RUSTKET_UI_TOUCHES`: a file that gets every finger that comes down, and how it goes, by `TouchFile`.
        let touches: URL?
        /// `RUSTKET_UI_WRITING`: `uikit` or `swiftui`, with `RUSTKET_UI_NO_CORE`: the list and the field over made
        /// messages in place of the app; or `plain`: `WritingPlainPage`.
        let writing: WritingTrial.Host?
        /// `RUSTKET_UI_LETTERS`: the field of that page corrects nothing, as when the person has switched it off.
        let onlyLetters: Bool
        /// `RUSTKET_UI_ROOM_LEFT`: the field of that page begins with a text that leaves room for so many units.
        let roomLeft: Int?
        /// `RUSTKET_UI_PUSH_TOKEN`, hex digits, or `RUSTKET_UI_PUSH_FAIL`: the answer to a registration for
        /// notifications, in place of Apple's.
        let pushAnswer: MadePushCenter.Answer?
        /// `RUSTKET_UI_PUSH_LOG`: a file that gets what became of each notification, by `PushFile`.
        let pushLog: URL?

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
            isCaptured = environment["RUSTKET_UI_CAPTURED"] == "1"
            tellsBackground = environment["RUSTKET_UI_BACKGROUND"] == "1"
            frames = environment["RUSTKET_UI_FRAMES"].map { URL(fileURLWithPath: $0) }
            touches = environment["RUSTKET_UI_TOUCHES"].map { URL(fileURLWithPath: $0) }
            writing = environment["RUSTKET_UI_WRITING"].flatMap(WritingTrial.Host.init)
            onlyLetters = environment["RUSTKET_UI_LETTERS"] == "1"
            roomLeft = environment["RUSTKET_UI_ROOM_LEFT"].flatMap { Int($0) }
            pushLog = environment["RUSTKET_UI_PUSH_LOG"].map { URL(fileURLWithPath: $0) }
            let token = environment["RUSTKET_UI_PUSH_TOKEN"]
            // Digits that are none are a failure too: never a real registration in their place.
            pushAnswer =
                environment["RUSTKET_UI_PUSH_FAIL"] == "1"
                ? .failure : token.map { Self.bytes($0).map { .token($0) } ?? .failure }
        }

        private static func bytes(_ hex: String) -> Data? {
            let digits = hex.compactMap(\.hexDigitValue)
            guard !digits.isEmpty, digits.count == hex.count, digits.count.isMultiple(of: 2) else { return nil }
            return Data(stride(from: 0, to: digits.count, by: 2).map { UInt8(digits[$0] << 4 | digits[$0 + 1]) })
        }

        /// None for an app with folders of its own and no made answer: a walk must not get the system's question
        /// unasked, nor register this simulator with Apple.
        @MainActor
        func push(_ real: any PushPlatform) -> (any PushPlatform)? {
            if let pushAnswer { return MadePushCenter(real, answer: pushAnswer) }
            return root == nil ? real : nil
        }

        @MainActor
        func apply(to app: AppModel) {
            if still { UIView.setAnimationsEnabled(false) }
            if adds { app.openAddServer() }
            if isCaptured {
                NotificationCenter.default.addObserver(
                    forName: UIScene.didActivateNotification, object: nil, queue: .main
                ) { _ in
                    MainActor.assumeIsolated {
                        for case let scene as UIWindowScene in UIApplication.shared.connectedScenes {
                            scene.traitOverrides.sceneCaptureState = .active
                        }
                    }
                }
            }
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

    /// The system's notifications with a made answer to `register()`: Apple is not asked.
    @MainActor
    final class MadePushCenter: PushPlatform {
        enum Answer: Equatable, Sendable {
            case token(Data)
            case failure
        }

        private let real: any PushPlatform
        private let answer: Answer
        private var token: @MainActor (PushToken) -> Void = { _ in }
        private var failed: @MainActor () -> Void = {}

        init(_ real: any PushPlatform, answer: Answer) {
            self.real = real
            self.answer = answer
        }

        func connect(
            token: @escaping @MainActor (PushToken) -> Void, failed: @escaping @MainActor () -> Void,
            arrived: @escaping @MainActor (String) async -> Bool, tapped: @escaping @MainActor (DeliveredPush) -> Void
        ) {
            self.token = token
            self.failed = failed
            real.connect(token: { _ in }, failed: {}, arrived: arrived, tapped: tapped)
        }

        func permission() async -> PushPermission { await real.permission() }

        func ask() async -> Bool { await real.ask() }

        /// A moment later, as the system does.
        func register() {
            Task {
                try? await Task.sleep(for: .milliseconds(200))
                switch answer {
                case .token(let data): token(PushToken(data))
                case .failure: failed()
                }
            }
        }

        func unregister() { real.unregister() }

        func delivered() async -> [DeliveredPush] { await real.delivered() }

        func remove(_ ids: [String]) { real.remove(ids) }

        func removeAll() async { await real.removeAll() }

        func setBadge(_ number: Int) async { await real.setBadge(number) }
    }
#endif
