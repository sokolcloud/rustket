import Foundation

/// What the list knows of whether it is before the person's eyes. Whoever shows the list tells every change.
public struct ListOnScreen: Equatable, Sendable {
    /// It is in the key window.
    public var isInKeyWindow: Bool
    /// `viewDidAppear` came, and no `viewWillDisappear` since.
    public var hasAppeared: Bool
    /// A push, a swipe back or a turn runs.
    public var isInTransition: Bool
    /// Something is presented over it or over a parent of it.
    public var isPresentedOver: Bool

    public init(isInKeyWindow: Bool, hasAppeared: Bool, isInTransition: Bool, isPresentedOver: Bool) {
        self.isInKeyWindow = isInKeyWindow
        self.hasAppeared = hasAppeared
        self.isInTransition = isInTransition
        self.isPresentedOver = isPresentedOver
    }

    static let away = ListOnScreen(
        isInKeyWindow: false, hasAppeared: false, isInTransition: false, isPresentedOver: false)
}

/// Whether a room or a thread is before the person's eyes: every part has to say so.
enum RoomOnScreen {
    /// `isInFront`: the app's half, `FrontRules`.
    static func holds(isOpen: Bool, isInFront: Bool, list: ListOnScreen) -> Bool {
        isOpen && isInFront && list.isInKeyWindow && list.hasAppeared && !list.isInTransition && !list.isPresentedOver
    }
}

enum FrontRules {
    /// The room or the thread whose page is on top of everything of the app, never the room under its thread; nil:
    /// none. `isActive`: of the scene, which is not so under Notification Center or in the app switcher either.
    /// `isCovered`: by a question, a warning or the browser window.
    static func chat(_ places: [HomePlace], isActive: Bool, isCovered: Bool) -> Chat? {
        guard isActive, !isCovered, case .chat(let chat)? = places.last else { return nil }
        return chat
    }
}

/// Whether what a list shows counts as seen, frame by frame: it stands still with no finger on it, or it has gone
/// exactly with the finger, and slowly, for some time. A fling does neither; a quick flick is over before, and
/// a slow one is too quick.
public struct SettledRule: Sendable {
    public struct Frame: Sendable {
        let time: TimeInterval
        let offset: CGFloat
        let finger: CGFloat?
        let isMovedByApp: Bool

        /// `time`: when the screen shows it; `finger`: where it is, from the window's upper edge; nil: none is on the
        /// list.
        public init(time: TimeInterval, offset: CGFloat, finger: CGFloat?, isMovedByApp: Bool) {
            self.time = time
            self.offset = offset
            self.finger = finger
            self.isMovedByApp = isMovedByApp
        }
    }

    /// Both places are rounded to the screen's pixels.
    private static let tolerance: CGFloat = 1
    private static let still = 2
    /// Points a second under a finger. This and `needed`: measured, see the README.
    private static let slow: CGFloat = 800
    /// So long the list goes slowly with the finger before what it shows counts. A flick begins slowly too, and a
    /// finger that catches a fling holds the list for a moment.
    private static let needed: TimeInterval = 0.15
    /// The speed is that of the last thirtieth of a second: a finger that is felt 60 times a second moves the list in
    /// every other frame of a screen that draws 120.
    private static let stretch: TimeInterval = 1.0 / 30

    private var last: Frame?
    private var stood = 0
    /// The way of each frame of the last stretch in which the list went with the finger.
    private var steps: [(time: TimeInterval, way: CGFloat)] = []
    private var held: TimeInterval = 0

    public init() {}

    /// To be told of every frame while the list may move, and once more after it has got other lines.
    public mutating func next(_ frame: Frame) -> Bool {
        defer { last = frame }
        guard let last else { return false }
        let way = frame.offset - last.offset
        // A list is at rest only once no finger holds it any more.
        stood = way == 0 && frame.finger == nil && last.finger == nil ? stood + 1 : 0
        // The scroll indicator is announced as a finger too, and the list goes further than that. Past its end it
        // stays behind, and a fling that is caught goes on while the finger rests.
        guard !frame.isMovedByApp, let finger = frame.finger, let before = last.finger,
            abs(way + (finger - before)) <= Self.tolerance, isSlow(abs(way), in: frame.time - last.time)
        else {
            startAgain()
            return !frame.isMovedByApp && stood >= Self.still
        }
        // Nobody knows how the list went during a frame that came late.
        held += min(frame.time - last.time, Self.stretch)
        return held >= Self.needed
    }

    private mutating func isSlow(_ way: CGFloat, in time: TimeInterval) -> Bool {
        steps.append((time, way))
        var (rest, all, used) = (Self.stretch, CGFloat(0), 0)
        for step in steps.reversed() where rest > 0 {
            all += step.time > rest ? step.way * rest / step.time : step.way
            rest -= step.time
            used += 1
        }
        steps.removeFirst(steps.count - used)
        return all <= Self.slow * Self.stretch
    }

    /// The offset was moved to keep the lines in their place: that is no movement.
    public mutating func shifted(by distance: CGFloat) {
        guard let last else { return }
        self.last = Frame(
            time: last.time, offset: last.offset + distance, finger: last.finger, isMovedByApp: last.isMovedByApp)
    }

    /// What the finger has done so far does not count.
    public mutating func startAgain() {
        steps = []
        held = 0
    }
}
