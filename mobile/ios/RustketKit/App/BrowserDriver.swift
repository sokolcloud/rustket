import Observation

/// The sign-in whose page the browser window shows.
@MainActor
protocol WindowOwner: AnyObject {
    var serverId: String { get }
    /// What to open; nil when the sign-in has ended or something else is asked by now.
    func page() -> BrowserPending?
    func windowOpened(_ number: Int)
    /// `failed`: it could not open. Otherwise it may not open now, and the sign-in goes on.
    func windowNotOpened(failed: Bool)
    func windowEnded(_ end: WindowEnd)
    func windowGone()
}

/// The browser window, one at a time. It has *ended* when it gave its answer or was closed, and is
/// *gone* when it has left the screen, a moment later: what is to be seen waits for that.
@MainActor
@Observable
public final class BrowserDriver {
    /// From `open` until gone: something of ours lies over the app.
    public private(set) var isUp = false

    private struct Shown {
        let number: Int
        var hasEnded = false
    }

    /// How long an ended window may take to leave the screen.
    @ObservationIgnored let bound: Duration
    /// The links that the core is looking at, also those of a window. One may belong to a sign-in that is
    /// pending, of whatever workspace, and the state does not show that.
    var linksUnderWay = 0
    @ObservationIgnored private let window: (any BrowserWindow)?
    @ObservationIgnored private let mayOpen: @MainActor (String) -> Bool
    @ObservationIgnored private let onSettled: @MainActor () -> Void
    @ObservationIgnored private let log: @Sendable (String) -> Void
    @ObservationIgnored private var number = 0
    @ObservationIgnored private var shown: Shown?
    /// Of the window that is up, or of the last one.
    @ObservationIgnored private weak var owner: (any WindowOwner)?
    /// Its window opens once the scene is active.
    @ObservationIgnored private weak var waiting: (any WindowOwner)?
    @ObservationIgnored private var isActive = false
    @ObservationIgnored private var timer: Task<Void, Never>?
    @ObservationIgnored private var closed = false

    /// `mayOpen` says whether the sign-in screen of a server id is on screen with nothing asked over it;
    /// `onSettled` hears that a window is gone, or that something else of a browser sign-in has ended. The
    /// closures are kept after `close()`, so they must not hold the core.
    init(
        window: (any BrowserWindow)?, bound: Duration = .seconds(5), mayOpen: @escaping @MainActor (String) -> Bool,
        onSettled: @escaping @MainActor () -> Void,
        log: @escaping @Sendable (String) -> Void
    ) {
        self.window = window
        self.bound = bound
        self.mayOpen = mayOpen
        self.onSettled = onSettled
        self.log = log
    }

    /// Up, or about to open.
    var isBusy: Bool { isUp || waiting != nil }

    /// At once, or when the scene is active again; the owner hears which way it went.
    func open(for next: any WindowOwner) {
        guard !closed, !isUp else { return next.windowNotOpened(failed: false) }
        if let waiting, waiting !== next { waiting.windowNotOpened(failed: false) }
        waiting = next
        if isActive { openWaiting() }
    }

    /// Also the end of what waits for the scene. Of another owner's window: nothing.
    func close(for ending: any WindowOwner) {
        if waiting === ending {
            waiting = nil
            ending.windowNotOpened(failed: false)
        }
        guard owner === ending, let shown, !shown.hasEnded else { return }
        // First: the window may say that it is gone before `close()` returns.
        ended(shown.number, .closed)
        window?.close()
    }

    func scene(active: Bool) {
        guard !closed else { return }
        isActive = active
        if active { openWaiting() }
    }

    /// Something of a browser sign-in has ended with no state shown after it: what waited for that looks
    /// again.
    func settled() {
        if !closed { onSettled() }
    }

    /// Does not wait for the window to be gone.
    func close() {
        guard !closed else { return }
        closed = true
        timer?.cancel()
        waiting = nil
        if let shown, !shown.hasEnded { window?.close() }
        shown = nil
    }

    private func openWaiting() {
        guard let next = waiting else { return }
        waiting = nil
        guard mayOpen(next.serverId), let page = next.page() else { return next.windowNotOpened(failed: false) }
        number += 1
        let number = number
        shown = Shown(number: number)
        owner = next
        isUp = true
        next.windowOpened(number)
        let opened = window?.open(
            page.address, scheme: page.scheme,
            ended: { [weak self] in self?.ended(number, $0) },
            gone: { [weak self] in self?.gone(number) })
        guard opened != true else { return }
        shown = nil
        isUp = false
        next.windowNotOpened(failed: true)
    }

    private func ended(_ number: Int, _ end: WindowEnd) {
        guard !closed, shown?.number == number, shown?.hasEnded == false else { return }
        shown?.hasEnded = true
        timer = Task { [weak self, bound] in
            guard (try? await Task.sleep(for: bound)) != nil else { return }
            self?.overdue(number)
        }
        owner?.windowEnded(end)
    }

    private func overdue(_ number: Int) {
        guard !closed, shown?.number == number else { return }
        log("the browser window ended and did not go in time")
        gone(number)
    }

    private func gone(_ number: Int) {
        guard !closed, let shown, shown.number == number else { return }
        if !shown.hasEnded { ended(number, .closed) }
        timer?.cancel()
        self.shown = nil
        isUp = false
        owner?.windowGone()
        settled()
    }
}

extension BrowserDriver: CustomReflectable {
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
