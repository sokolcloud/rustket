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

/// The system's side of notifications. Its answers to `register()` come through what `connect` was given.
@MainActor
public protocol PushPlatform: AnyObject {
    /// Takes the place of what an earlier call gave.
    func connect(token: @escaping @MainActor (PushToken) -> Void, failed: @escaping @MainActor () -> Void)
    func permission() async -> PushPermission
    /// Puts the system's question; it stands until the person answers.
    func ask() async -> Bool
    func register()
    func unregister()
}
