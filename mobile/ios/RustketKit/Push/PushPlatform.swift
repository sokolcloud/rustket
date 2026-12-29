import Foundation

/// Whether the system lets the app show notifications; `never`: the person was not asked yet.
public enum PushPermission: Equatable, Sendable { case never, denied, granted }

/// The phone's address for notifications. Never kept, printed or compared here.
public struct PushToken: Sendable, Unprinted {
    private let data: Data

    public init(_ data: Data) {
        self.data = data
    }

    /// Two digits a byte, in lower case.
    var hex: String {
        let digits = Array("0123456789abcdef")
        return String(data.flatMap { [digits[Int($0 >> 4)], digits[Int($0 & 15)]] })
    }
}

/// A notification as the system holds it. Printed it shows nothing.
public struct DeliveredPush: Sendable, Unprinted {
    /// Of a push that the server repeats the same one, with a later `date`.
    public let id: String
    public let date: Date
    /// As JSON; its content comes from outside.
    public let userInfo: String

    public init(id: String, date: Date, userInfo: String) {
        self.id = id
        self.date = date
        self.userInfo = userInfo
    }
}

/// The system's side of notifications. Its answers to `register()` come through what `connect` was given.
@MainActor
public protocol PushPlatform: AnyObject {
    /// Takes the place of what an earlier call gave. `arrived`: a notification came while the app is in front, its
    /// `userInfo` as JSON; whether it is shown. `tapped`: the person has opened one; one that waited for this call is
    /// handed over before it returns (`PushInbox`).
    func connect(
        token: @escaping @MainActor (PushToken) -> Void, failed: @escaping @MainActor () -> Void,
        arrived: @escaping @MainActor (String) async -> Bool, tapped: @escaping @MainActor (DeliveredPush) -> Void)
    func permission() async -> PushPermission
    /// Puts the system's question; it stands until the person answers.
    func ask() async -> Bool
    func register()
    func unregister()
    /// What stands in the Notification Center.
    func delivered() async -> [DeliveredPush]
    /// Leaves the number on the icon as it is.
    func remove(_ ids: [String])
    func removeAll() async
    /// The number on the icon; 0: none. No notification goes with it. An error ends here.
    func setBadge(_ number: Int) async
}
