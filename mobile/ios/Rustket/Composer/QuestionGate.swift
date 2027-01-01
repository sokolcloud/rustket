import RustketKit
import UIKit

/// The clock of the rests that a view makes for itself, and of a wait that it tells of only when it is long. A test has
/// one of its own.
@MainActor
enum RestClock {
    static var now: @MainActor () -> ContinuousClock.Instant = { .now }
    static var wait: @MainActor (ContinuousClock.Instant) async throws -> Void = {
        try await Task.sleep(until: $0, clock: .continuous)
    }
}

/// When the button under a question works: once the person has had the question before their eyes for a while without a
/// break. A tap that was meant for "Send", or for what stood over the page, is not the yes. Nor does a second tap on the
/// yes send: "Send" stands in its place once the question has gone, and rests for as long.
@MainActor
final class QuestionGate {
    /// Android's.
    static let delay = FieldTap.rest
    /// Nobody tells of a menu or a sheet that comes or goes: so often it is looked for one while the question stands.
    private static let pause = Duration.milliseconds(100)

    /// Told once for each question, when it can be seen first.
    var seen: () -> Void = {}

    /// "Send" is off for a while, for a question has just gone, whatever took it away.
    private(set) var isResting = false {
        didSet { if isResting != oldValue { rests(isResting) } }
    }
    var rests: (Bool) -> Void = { _ in }

    private let isInSight: @MainActor () -> Bool
    /// A test has a clock of its own.
    var now: @MainActor () -> ContinuousClock.Instant
    private var gate = ConfirmGate(delay: QuestionGate.delay)
    private var question: UInt64 = 0
    private var isAsked = false
    private var isSeen = false
    private var watch: Task<Void, Never>?

    init(
        now: @escaping @MainActor () -> ContinuousClock.Instant = { RestClock.now() },
        isInSight: @escaping @MainActor () -> Bool
    ) {
        self.now = now
        self.isInSight = isInSight
    }

    deinit { watch?.cancel() }

    /// Whether a question stands on the page. One that comes again is another one.
    func asks(_ isAsked: Bool) {
        guard isAsked != self.isAsked else { return }
        self.isAsked = isAsked
        watch?.cancel()
        watch = nil
        gate.hidden()
        isResting = !isAsked
        guard isAsked else { return rest() }
        question += 1
        isSeen = false
        watch = Task { [weak self] in
            while !Task.isCancelled {
                self?.look()
                do { try await Task.sleep(for: Self.pause) } catch { return }
            }
        }
    }

    private func rest() {
        let end = now() + Self.delay
        watch = Task { [weak self] in
            while !Task.isCancelled {
                guard let left = self?.now().duration(to: end) else { return }
                guard left > .zero else {
                    self?.isResting = false
                    return
                }
                do { try await Task.sleep(for: min(left, Self.pause)) } catch { return }
            }
        }
    }

    /// Something may lie over the question, or no longer.
    func look() {
        guard isAsked, isInSight() else { return gate.hidden() }
        gate.shown(question, at: now())
        guard !isSeen else { return }
        isSeen = true
        seen()
    }

    /// A finger comes down on the button.
    func touched() { gate.touched(at: now()) }

    /// Asked at the tap itself.
    func accepts() -> Bool {
        guard isInSight() else {
            gate.hidden()
            return false
        }
        return isAsked && gate.accepts(question, at: now())
    }
}

extension UIViewController {
    /// A sheet, an alert or a menu lies over it, or over whatever holds it.
    var isPresentedOver: Bool { !presentedOver.isEmpty }

    /// All of these, each before what lies over it.
    var presentedOver: [UIViewController] {
        var all: [UIViewController] = []
        func add(_ holder: UIViewController?) {
            guard let next = holder?.presentedViewController, !all.contains(where: { $0 === next }) else { return }
            all.append(next)
            add(next)
        }
        for holder in sequence(first: self, next: { $0.parent }) { add(holder) }
        add(viewIfLoaded?.window?.rootViewController)
        return all
    }
}
