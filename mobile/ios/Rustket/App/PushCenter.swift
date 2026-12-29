import RustketKit
import UIKit
import UserNotifications
import os

/// The system's notifications. One for the process: the system's answers come to `AppDelegate`, which knows no model.
@MainActor
final class PushCenter: PushPlatform {
    static let shared = PushCenter()

    private var token: @MainActor (PushToken) -> Void = { _ in }
    private var failed: @MainActor () -> Void = {}

    func connect(token: @escaping @MainActor (PushToken) -> Void, failed: @escaping @MainActor () -> Void) {
        self.token = token
        self.failed = failed
    }

    func permission() async -> PushPermission {
        switch await UNUserNotificationCenter.current().notificationSettings().authorizationStatus {
        case .notDetermined: return .never
        case .denied: return .denied
        default: return .granted
        }
    }

    func ask() async -> Bool {
        do {
            return try await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound, .badge])
        } catch {
            Self.log("notifications: not asked: \(type(of: error))")
            return false
        }
    }

    func register() { UIApplication.shared.registerForRemoteNotifications() }

    func unregister() { UIApplication.shared.unregisterForRemoteNotifications() }

    func received(_ data: Data) { token(PushToken(data)) }

    /// The description of the error is never told: it is the system's own text.
    func refused(_ error: any Error) {
        Self.log("notifications: no token: \(type(of: error))")
        failed()
    }

    private static func log(_ line: String) {
        Logger(subsystem: LogForwarder.subsystem, category: "app").info("\(line, privacy: .public)")
    }
}
