@testable import RustketKit

/// The browser window of a test, which says when it ends and when it has left the screen.
@MainActor
final class FakeWindow: BrowserWindow {
    private struct Shown {
        let ended: @MainActor (WindowEnd) -> Void
        let gone: @MainActor () -> Void
    }

    /// The addresses opened, in order. Never to be printed.
    private(set) var opened: [String] = []
    private(set) var schemes: [String] = []
    private(set) var closes = 0
    /// The next ones cannot open.
    var refuses = false
    /// Whether it is gone as soon as we close it.
    var goesOnClose = true
    private var shown: [Shown] = []

    func open(
        _ address: String, scheme: String, ended: @escaping @MainActor (WindowEnd) -> Void,
        gone: @escaping @MainActor () -> Void
    ) -> Bool {
        if refuses { return false }
        opened.append(address)
        schemes.append(scheme)
        shown.append(Shown(ended: ended, gone: gone))
        return true
    }

    func close() {
        closes += 1
        if goesOnClose { leave() }
    }

    /// The newest one, or the one of this number, from 0.
    func end(_ end: WindowEnd, _ number: Int? = nil) { shown[number ?? shown.count - 1].ended(end) }

    func leave(_ number: Int? = nil) { shown[number ?? shown.count - 1].gone() }

    /// Counts from the start again.
    func forget() {
        opened = []
        shown = []
    }

    func finish(_ end: WindowEnd) {
        self.end(end)
        leave()
    }
}
