import RustketKit
import UIKit

/// Tells a room's reading which lines stand before the person's eyes, in each frame while the list changes. Every
/// line named too much is a message marked as read that nobody has seen: in doubt a frame is not settled.
@MainActor
final class TimelineWitness {
    /// How the list stands in one frame.
    struct Look: Unprinted {
        /// When the screen shows it.
        let time: CFTimeInterval
        /// Of the lines that are laid out.
        let number: Int
        let viewing: UInt64
        let standing: TimelineStanding
        let offset: CGFloat
        /// Every line in the free area has its cell and its height.
        let isDrawn: Bool
        /// Neither a finger nor a fling: the app does, or the lines are getting another size.
        let isMovedByApp: Bool
    }

    /// So often it is looked whether something lies over a list at rest: the system tells nobody of its menus and
    /// sheets.
    private static let pause = Duration.milliseconds(500)

    weak var reading: ReadingModel?
    private weak var controller: UIViewController?
    /// Where the finger on the list is, from the window's upper edge.
    var finger: () -> CGFloat?
    /// There is no room for the list.
    var isCovered = false

    #if DEBUG
        /// For a test: whether each frame was settled.
        var heard: ((Bool) -> Void)?
        /// All that the reading is told of a frame.
        var looked: ((RoomLayout) -> Void)?
    #endif

    /// The phone is being turned: the lines are still on their way on screen.
    var isTurning = false
    private var hasAppeared = false
    private var rule = SettledRule()
    /// A line that was on screen in the last frame, and where it began in the content.
    private var mark: (id: String, top: CGFloat)?
    private(set) var told: ListOnScreen?
    private var watch: Task<Void, Never>?
    /// The number of a movement by the app whose end was not told yet.
    private var running: Int?
    private var lastTarget: Int?

    init(_ controller: UIViewController, finger: @escaping () -> CGFloat?) {
        self.controller = controller
        self.finger = finger
    }

    // Whether the list is before the person's eyes

    private var place: ListOnScreen {
        ListOnScreen(
            isInKeyWindow: controller?.viewIfLoaded?.window?.isKeyWindow ?? false,
            hasAppeared: hasAppeared && !isCovered, isInTransition: isInTransition, isPresentedOver: isPresentedOver)
    }

    /// The coordinator of a turn is told to the page alone.
    var isInTransition: Bool { isTurning || controller?.transitionCoordinator != nil }

    /// A sheet, an alert or a menu, over the list or over whatever holds it.
    private var isPresentedOver: Bool {
        var next: UIViewController? = controller
        while let holder = next {
            if holder.presentedViewController != nil { return true }
            next = holder.parent
        }
        return controller?.viewIfLoaded?.window?.rootViewController?.presentedViewController != nil
    }

    /// `changed`: called when the list is, or is no longer, before the person's eyes without a layout.
    func appeared(_ changed: @escaping @MainActor () -> Void) {
        hasAppeared = true
        watch?.cancel()
        watch = Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: Self.pause) } catch { return }
                guard let self else { return }
                if place != told { changed() }
                tellPlace()
            }
        }
        tellPlace()
    }

    func disappears() {
        hasAppeared = false
        isTurning = false
        watch?.cancel()
        watch = nil
        running = nil
        mark = nil
        rule = SettledRule()
        tellPlace()
    }

    func tellPlace() {
        let place = place
        told = place
        reading?.listChanged(place)
    }

    /// The list goes off the screen for good.
    func goes() {
        disappears()
        reading?.listGone()
    }

    // The layouts

    /// To be called in every frame until it says that the list is settled. `top`: where a line begins in the content.
    func sees(_ look: Look, top: (String) -> CGFloat?) -> Bool {
        // The offset was moved to hold the lines: only what they moved on screen is a movement.
        if let mark {
            if let now = top(mark.id) {
                if now != mark.top { rule.shifted(by: now - mark.top) }
            } else {
                // Nothing tells how the other lines have moved.
                rule.startAgain()
            }
        }
        if isInTransition { rule.startAgain() }
        mark = look.standing.anchor.flatMap { line in top(line.line.id).map { (line.line.id, $0) } }
        let isStill = rule.next(
            SettledRule.Frame(
                time: look.time, offset: look.offset, finger: finger(),
                isMovedByApp: look.isMovedByApp || running != nil))
        let isSettled = isStill && look.isDrawn
        #if DEBUG
            heard?(isSettled)
        #endif
        let place = place
        told = place
        let layout = RoomLayout(
            number: look.number, viewing: look.viewing, standing: look.standing, isSettled: isSettled, list: place)
        #if DEBUG
            looked?(layout)
        #endif
        reading?.laidOut(layout)
        return isSettled
    }

    // Movements

    func touched() { reading?.touched() }

    /// A movement that the person has asked the system for.
    func begins() { running = reading?.moves() }

    /// Each target once; nil: there is nothing new to go to.
    func takes(_ target: RustketKit.ScrollTarget?) -> ScrollTarget.Place? {
        guard let target, target.number != lastTarget else { return nil }
        lastTarget = target.number
        running = target.number
        return target.place
    }

    /// Nobody but a fling moves the list any more, wherever it stands.
    func ended() {
        guard let running else { return }
        self.running = nil
        reading?.moved(running)
    }
}

extension TimelineWitness: CustomReflectable {
    /// `dump` would print a message's id.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
