import RustketKit
import SwiftUI
import UIKit

/// Tells the app model of the scene's phases. For the outermost view: read in the `App`, the phase
/// is the sum of all scenes.
struct SceneLifecycle: ViewModifier {
    let app: AppModel

    @Environment(\.scenePhase) private var phase

    func body(content: Content) -> some View {
        content.onChange(of: phase, initial: true) { _, phase in
            switch phase {
            case .active: app.scene(.active)
            case .inactive: app.scene(.inactive)
            case .background: toBackground()
            @unknown default: break
            }
        }
    }

    /// iOS stops the process soon after this returns; the background task has to stand before that.
    private func toBackground() {
        let time = BackgroundTime()
        guard let suspended = app.scene(.background) else { return time.end() }
        Task {
            await suspended.value
            time.end()
        }
    }
}

/// Time to finish in the background, until `end()` or until iOS takes it back.
@MainActor
private final class BackgroundTime {
    private var id = UIBackgroundTaskIdentifier.invalid

    init() {
        id = UIApplication.shared.beginBackgroundTask(withName: "suspend") { self.end() }
    }

    func end() {
        guard id != .invalid else { return }
        UIApplication.shared.endBackgroundTask(id)
        id = .invalid
    }
}
