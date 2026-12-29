import UIKit

/// Only for what the system tells nobody else: its answers to a registration for notifications. They come after
/// `Launch()` was made, `didFinishLaunching` before it.
final class AppDelegate: NSObject, UIApplicationDelegate {
    func application(
        _ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken deviceToken: Data
    ) {
        PushCenter.shared.received(deviceToken)
    }

    func application(
        _ application: UIApplication, didFailToRegisterForRemoteNotificationsWithError error: any Error
    ) {
        PushCenter.shared.refused(error)
    }
}
