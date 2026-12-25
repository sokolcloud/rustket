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

/// Whether a room is before the person's eyes: every part has to say so.
enum RoomOnScreen {
    /// `isInFront`: the app's half, `FrontRules`.
    static func holds(isOpen: Bool, isInFront: Bool, list: ListOnScreen) -> Bool {
        isOpen && isInFront && list.isInKeyWindow && list.hasAppeared && !list.isInTransition && !list.isPresentedOver
    }
}

enum FrontRules {
    /// The room whose page is on top of everything of the app; nil: none. `isActive`: of the scene, which is not
    /// so under Notification Center or in the app switcher either. `isCovered`: by a question, a warning or the
    /// browser window.
    static func room(_ places: [HomePlace], isActive: Bool, isCovered: Bool) -> String? {
        guard isActive, !isCovered, case .room(let rid)? = places.last else { return nil }
        return rid
    }
}

/// Whether what a list shows counts as seen, frame by frame: it stands still, or it goes exactly as far as the
/// finger on it. A fling does neither.
public struct SettledRule: Sendable {
    public struct Frame: Sendable {
        let offset: CGFloat
        let finger: CGFloat?
        let isMovedByApp: Bool

        /// `finger`: where it is, from the window's upper edge; nil: none is on the list.
        public init(offset: CGFloat, finger: CGFloat?, isMovedByApp: Bool) {
            self.offset = offset
            self.finger = finger
            self.isMovedByApp = isMovedByApp
        }
    }

    /// Both places are rounded to the screen's pixels.
    private static let tolerance: CGFloat = 1
    private static let still = 2

    private var last: Frame?
    private var stood = 0

    public init() {}

    /// To be told of every frame while the list may move, and once more after it has got other lines.
    public mutating func next(_ frame: Frame) -> Bool {
        defer { last = frame }
        guard let last else { return false }
        stood = frame.offset == last.offset ? stood + 1 : 0
        guard !frame.isMovedByApp else { return false }
        if stood >= Self.still { return true }
        // The scroll indicator is announced as a finger too, and the list goes further than that. Past its end it
        // stays behind, and a fling that is caught goes on while the finger rests.
        guard let finger = frame.finger, let before = last.finger, finger != before else { return false }
        return abs((frame.offset - last.offset) + (finger - before)) <= Self.tolerance
    }

    /// The offset was moved to keep the lines in their place: that is no movement.
    public mutating func shifted(by distance: CGFloat) {
        guard let last else { return }
        self.last = Frame(offset: last.offset + distance, finger: last.finger, isMovedByApp: last.isMovedByApp)
    }
}
