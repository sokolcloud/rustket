#if DEBUG
    import UIKit

    /// Every finger that comes down in the app, in a file for the walks: a line with its place in the window, in
    /// points. A simulator loses a tap now and then, and XCTest does not tell.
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

        private func write(_ point: CGPoint) {
            try? file.write(contentsOf: Data("\(Int(point.x)) \(Int(point.y))\n".utf8))
        }

        /// Never recognizes anything, so that nothing waits for it or loses to it.
        private final class Fingers: UIGestureRecognizer {
            private let came: @MainActor (CGPoint) -> Void

            init(_ came: @escaping @MainActor (CGPoint) -> Void) {
                self.came = came
                super.init(target: nil, action: nil)
                cancelsTouchesInView = false
                delaysTouchesBegan = false
                delaysTouchesEnded = false
            }

            override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
                for touch in touches { came(touch.location(in: nil)) }
                state = .failed
            }
        }
    }
#endif
