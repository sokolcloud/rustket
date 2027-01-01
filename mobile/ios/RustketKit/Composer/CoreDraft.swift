import RustketCore

/// The core's draft of a room follows the text of its composer: the core shows it to the list, and computes that anew
/// each time. Never read: the composer lives longer than the page, and an answer could bring back a text that has
/// just been sent.
@MainActor
final class CoreDraft {
    static let pause = Duration.milliseconds(500)

    /// Nil while no page has the room open.
    private var calls: (any RoomCalls)?
    private var text = ""
    private var given = ""
    private var timer: Task<Void, Never>?
    private let clock: ModelClock

    init(clock: ModelClock) { self.clock = clock }

    /// Once somebody makes a pause, and at once when it is empty.
    func follow(_ text: String) {
        let next = FieldRules.isBlank(text) ? "" : text
        guard next != self.text else { return }
        self.text = next
        timer?.cancel()
        timer = nil
        guard calls != nil, next != given else { return }
        if next.isEmpty { return give() }
        let until = clock.now() + Self.pause
        timer = Task { [weak self, clock] in
            do { try await clock.wait(until) } catch { return }
            if !Task.isCancelled { self?.give() }
        }
    }

    func give() {
        timer?.cancel()
        timer = nil
        guard let calls, text != given else { return }
        calls.setDraft(text)
        given = text
    }

    /// The core has written one by itself, which it is not to have.
    func empties() {
        guard let calls, text.isEmpty else { return }
        calls.setDraft("")
        given = ""
    }

    func open(_ calls: any RoomCalls) {
        self.calls = calls
        give()
    }

    /// Before the room is let go of.
    func close() {
        give()
        drop()
    }

    /// Whoever typed is not signed in any more.
    func drop() {
        timer?.cancel()
        timer = nil
        calls = nil
    }
}

extension CoreDraft: CustomReflectable {
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
