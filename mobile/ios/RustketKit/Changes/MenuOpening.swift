import Observation
import RustketCore

/// One opening of a message's menu. What the row offers by itself is there at once, the rest with the core's answer.
@MainActor
@Observable
public final class MenuOpening {
    public let message: String
    public private(set) var menu: MessageMenu
    /// False: the core's answer may still add something.
    public private(set) var isWhole = false
    /// The core has answered, so nothing is missing.
    public private(set) var isAnswered = false
    /// Why it has not.
    public private(set) var failure: LocalizedText?

    @ObservationIgnored private var waiting: [@MainActor (MessageMenu) -> Void] = []

    init(_ message: String, _ menu: MessageMenu) {
        self.message = message
        self.menu = menu
    }

    /// Runs `then` once with the whole menu, now when it is there. It is always run: also when nothing comes any more.
    public func whole(_ then: @escaping @MainActor (MessageMenu) -> Void) {
        if isWhole { then(menu) } else { waiting.append(then) }
    }

    /// All of it is there or on its way.
    var mayFill: Bool { isAnswered || !isWhole }

    /// Nil: no answer comes, and the menu stays as it is. Only the first one counts.
    func end(_ next: MessageMenu? = nil, failure: LocalizedText? = nil) {
        guard !isWhole else { return }
        if let next, next != menu { menu = next }
        isAnswered = next != nil
        self.failure = failure
        isWhole = true
        let ready = waiting
        waiting = []
        for then in ready { then(menu) }
    }
}

extension MenuOpening: CustomReflectable {
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
