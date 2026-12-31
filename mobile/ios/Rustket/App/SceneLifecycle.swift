import RustketKit
import SwiftUI
import UIKit
import os

/// Tells the app model of the scene's phases. For the outermost view: read in the `App`, the phase
/// is the sum of all scenes.
struct SceneLifecycle: ViewModifier {
    let app: AppModel

    @Environment(\.scenePhase) private var phase
    @State private var uploads: UploadTime

    init(app: AppModel, uploads: UploadTime = UploadTime()) {
        self.app = app
        _uploads = State(initialValue: uploads)
    }

    func body(content: Content) -> some View {
        content.onChange(of: phase, initial: true) { _, phase in
            switch phase {
            case .active:
                uploads.back()
                app.scene(.active)
            case .inactive: app.scene(.inactive)
            case .background: toBackground()
            @unknown default: break
            }
        }
    }

    /// iOS stops the process soon after this returns; the background task has to stand before that.
    private func toBackground() {
        uploads.away(app)
        let time = BackgroundTime()
        guard let suspended = app.scene(.background) else { return time.end() }
        Task {
            await suspended.value
            time.end()
            #if DEBUG
                LaunchOptions.current.backgroundDone()
            #endif
        }
    }
}

/// Time to finish in the background, until `end()` or until iOS takes it back.
@MainActor
final class BackgroundTime {
    private var id = UIBackgroundTaskIdentifier.invalid

    init() {
        id = UIApplication.shared.beginBackgroundTask(withName: "suspend") { self.end() }
    }

    func end() {
        guard id != .invalid else { return }
        let left = Self.words(UIApplication.shared.backgroundTimeRemaining)
        Logger(subsystem: LogForwarder.subsystem, category: "app")
            .info("background time left: \(left, privacy: .public)")
        UIApplication.shared.endBackgroundTask(id)
        id = .invalid
    }

    /// iOS gives a very large number while the app is in front.
    nonisolated static func words(_ seconds: TimeInterval) -> String {
        seconds < 100_000 ? "\(Int(max(0, seconds))) s" : "unlimited"
    }
}
