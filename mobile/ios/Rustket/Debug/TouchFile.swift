#if DEBUG
    import UIKit

    /// Every finger in the app, in a file for the walks: a line with its place in the window, in points, when it comes
    /// down, and one when it goes: "up" when it was lifted, "cancelled" when the system took it away, "lost" when that
    /// was without a word. A simulator loses a tap now and then, and XCTest does not tell.
    @MainActor
    final class TouchFile {
        static let current = LaunchOptions.current.touches.flatMap { TouchFile($0) }

        private let file: FileHandle

        /// A second start of the app goes on in the same file.
        private init?(_ url: URL) {
            if !FileManager.default.fileExists(atPath: url.path) {
                FileManager.default.createFile(atPath: url.path, contents: nil)
            }
            guard let file = try? FileHandle(forWritingTo: url), (try? file.seekToEnd()) != nil else { return nil }
            self.file = file
        }

        func start() {
            for case let scene as UIWindowScene in UIApplication.shared.connectedScenes {
                scene.windows.forEach(follow)
            }
            NotificationCenter.default.addObserver(
                self, selector: #selector(windowCame), name: UIWindow.didBecomeVisibleNotification, object: nil)
        }

        @objc private func windowCame(_ note: Notification) {
            if let window = note.object as? UIWindow { follow(window) }
        }

        private func follow(_ window: UIWindow) {
            guard window.gestureRecognizers?.contains(where: { $0 is Fingers }) != true else { return }
            window.addGestureRecognizer(Fingers { [weak self] in self?.write($0) })
        }

        private func write(_ line: String) {
            try? file.write(contentsOf: Data("\(line)\n".utf8))
        }

        /// Never recognizes anything, so that nothing waits for it or loses to it.
        private final class Fingers: UIGestureRecognizer {
            private let tells: @MainActor (String) -> Void
            /// The fingers that are there: when each came down, and where it was last.
            private var downs: [ObjectIdentifier: (since: TimeInterval, place: String)] = [:]

            init(_ tells: @escaping @MainActor (String) -> Void) {
                self.tells = tells
                super.init(target: nil, action: nil)
                cancelsTouchesInView = false
                delaysTouchesBegan = false
                delaysTouchesEnded = false
            }

            override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
                for touch in touches {
                    let place = place(touch)
                    downs[ObjectIdentifier(touch)] = (touch.timestamp, place)
                    tells(place)
                }
            }

            override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent) {
                for touch in touches { downs[ObjectIdentifier(touch)]?.place = place(touch) }
            }

            override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) { went("up", touches) }

            override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) { went("cancelled", touches) }

            override func reset() {
                super.reset()
                // The clock of a touch's timestamp.
                let now = ProcessInfo.processInfo.systemUptime
                for finger in downs.values { tells("lost \(finger.place) after \(Self.time(finger.since, now))") }
                downs = [:]
            }

            // It hears the end also when a list has begun to scroll.
            override func canBePrevented(by other: UIGestureRecognizer) -> Bool { false }

            override func canPrevent(_ other: UIGestureRecognizer) -> Bool { false }

            private func went(_ how: String, _ touches: Set<UITouch>) {
                for touch in touches {
                    // The system may take a finger away without a new time.
                    let end = touch.phase == .ended ? touch.timestamp : ProcessInfo.processInfo.systemUptime
                    let since = downs.removeValue(forKey: ObjectIdentifier(touch))?.since ?? end
                    tells("\(how) \(place(touch)) after \(Self.time(since, end))")
                }
                if downs.isEmpty { state = .failed }
            }

            private static func time(_ since: TimeInterval, _ end: TimeInterval) -> String {
                "\(Int(((end - since) * 1000).rounded())) ms"
            }

            private func place(_ touch: UITouch) -> String {
                let point = touch.location(in: nil)
                return "\(Int(point.x)) \(Int(point.y))"
            }
        }
    }
#endif
