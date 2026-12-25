/// Time of the system in which the app may still run after it has left the screen, so that a message that was sent
/// gets its answer. The app implements it; the suspension has a time of its own.
@MainActor
public protocol SendingTime: AnyObject {
    /// `isOver`: the system takes the time back. It is answered with `end` before it returns.
    func start(_ isOver: @escaping @MainActor () -> Void) -> Int
    /// Once for each `start`, by its number.
    func end(_ number: Int)
}
