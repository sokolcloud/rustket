import Foundation
import RustketKit
import UIKit
import UserNotifications
import os

/// The system's notifications. One for the process: the system's answers come to `AppDelegate`, which knows no model.
@MainActor
final class PushCenter: NSObject, PushPlatform {
    static let shared = PushCenter()

    private var token: @MainActor (PushToken) -> Void = { _ in }
    private var failed: @MainActor () -> Void = {}
    private var arrived: @MainActor (String) async -> Bool = { _ in false }
    private let taps = PushInbox()

    /// Before the app has finished launching: the system gives the tap that started it only to a delegate that is there
    /// by then.
    func listen() { UNUserNotificationCenter.current().delegate = self }

    var isListening: Bool { UNUserNotificationCenter.current().delegate === self }

    func connect(
        token: @escaping @MainActor (PushToken) -> Void, failed: @escaping @MainActor () -> Void,
        arrived: @escaping @MainActor (String) async -> Bool, tapped: @escaping @MainActor (DeliveredPush) -> Void
    ) {
        self.token = token
        self.failed = failed
        self.arrived = arrived
        taps.connect(tapped)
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

    /// Not on the main actor: each notification is written as JSON.
    nonisolated func delivered() async -> [DeliveredPush] {
        await UNUserNotificationCenter.current().deliveredNotifications().map(Self.push)
    }

    func remove(_ ids: [String]) {
        UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: ids)
        Self.tell("removed \(ids.count)")
    }

    func removeAll() async {
        let count = await UNUserNotificationCenter.current().deliveredNotifications().count
        UNUserNotificationCenter.current().removeAllDeliveredNotifications()
        if count > 0 { Self.tell("removed \(count)") }
    }

    func setBadge(_ number: Int) async {
        do {
            try await UNUserNotificationCenter.current().setBadgeCount(number)
            Self.tell("badge \(number)")
        } catch {
            Self.log("notifications: no number on the icon: \(type(of: error))")
        }
    }

    /// A notification came while the app is in front: whether it is shown.
    func arrives(_ userInfo: [AnyHashable: Any]) async -> Bool { await arrived(Self.json(userInfo)) }

    /// The person has opened a notification.
    func opened(_ id: String, _ date: Date, _ userInfo: [AnyHashable: Any]) {
        taps.take(DeliveredPush(id: id, date: date, userInfo: Self.json(userInfo)))
    }

    /// What cannot be written as JSON is an empty object: the core reads nothing in it.
    nonisolated static func json(_ userInfo: [AnyHashable: Any]) -> String {
        guard JSONSerialization.isValidJSONObject(userInfo),
            let data = try? JSONSerialization.data(withJSONObject: userInfo)
        else { return "{}" }
        return String(bytes: data, encoding: .utf8) ?? "{}"
    }

    private nonisolated static func push(_ notification: UNNotification) -> DeliveredPush {
        let request = notification.request
        return DeliveredPush(
            id: request.identifier, date: notification.date, userInfo: json(request.content.userInfo))
    }

    /// For the walks; nothing of a notification is in it.
    private static func tell(_ line: String) {
        #if DEBUG
            PushFile.current?.write(line)
        #endif
    }

    private static func log(_ line: String) {
        Logger(subsystem: LogForwarder.subsystem, category: "app").info("\(line, privacy: .public)")
    }
}

/// The system calls it on the main thread.
extension PushCenter: @preconcurrency UNUserNotificationCenterDelegate {
    func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification,
        withCompletionHandler done: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        let userInfo = notification.request.content.userInfo
        Task {
            let isShown = await arrives(userInfo)
            done(isShown ? [.banner, .list, .sound] : [])
            Self.tell(isShown ? "arrived shown" : "arrived silent")
        }
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
        withCompletionHandler done: @escaping () -> Void
    ) {
        defer { done() }
        // Not when it was swept away.
        guard response.actionIdentifier == UNNotificationDefaultActionIdentifier else { return }
        let notification = response.notification
        opened(notification.request.identifier, notification.date, notification.request.content.userInfo)
        Self.tell("tapped")
    }
}
