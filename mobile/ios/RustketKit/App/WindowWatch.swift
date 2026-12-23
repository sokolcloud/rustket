/// Whether the sign-in window has left without a word: iOS can take it away and call no handler. To be
/// asked every `step` while the window is thought to be open. One that was never seen is not judged: the
/// system may still be asking whether it may open.
public struct WindowWatch: Sendable {
    public static let step = Duration.milliseconds(500)

    private var seen = false
    private var misses = 0

    public init() {}

    /// `active`: the scene is in front; `shown`: something lies over the app's screen. True once it was
    /// missed twice in a row.
    public mutating func isGone(active: Bool, shown: Bool) -> Bool {
        if shown { seen = true }
        misses = active && seen && !shown ? misses + 1 : 0
        return misses >= 2
    }

    /// Looks every `step`, until `look` gives nil or the window is gone, which it tells once.
    @MainActor
    public static func run(
        every step: Duration = step, look: @MainActor () -> (active: Bool, shown: Bool)?, gone: @MainActor () -> Void
    ) async {
        var watch = WindowWatch()
        while (try? await Task.sleep(for: step)) != nil, let seen = look() {
            if watch.isGone(active: seen.active, shown: seen.shown) { return gone() }
        }
    }
}
