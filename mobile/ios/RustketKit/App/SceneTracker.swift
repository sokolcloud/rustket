/// Turns the phases of the scene into moves of the app. A system sheet or a pull of Notification
/// Center makes the scene inactive and active again: neither is a move, since a `resume()` without
/// a `suspend()` reconnects every live session. The process starts in the background, and the core
/// suspended, so the first active is a move to the foreground too.
public struct SceneTracker: Equatable, Sendable {
    public enum Phase: Sendable { case active, inactive, background }
    public enum Move: Equatable, Sendable { case foreground, background }

    private(set) var inFront = false

    public init() {}

    public mutating func take(_ phase: Phase) -> Move? {
        switch phase {
        case .active:
            guard !inFront else { return nil }
            inFront = true
            return .foreground
        case .inactive:
            return nil
        case .background:
            guard inFront else { return nil }
            inFront = false
            return .background
        }
    }
}
