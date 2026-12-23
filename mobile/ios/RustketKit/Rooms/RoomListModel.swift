import Observation
import RustketCore

/// A room's page against the list.
public enum RoomPlace: Equatable, Sendable, Unprinted {
    case shown(RoomRow)
    /// The list has not loaded yet.
    case waiting
    /// The whole list has loaded without the room.
    case gone
}

/// One account's rooms as the screen draws them. While a finger is on the list, or it moves, no newer
/// list comes into it: a tap opens the room that was touched.
@MainActor
@Observable
public final class RoomListModel {
    public private(set) var shown = RoomListView.empty
    /// The newest list, held back or not; without a session none.
    private(set) var latest = RoomListSnapshot.none
    /// Whether the line about secrets that are only in memory stands above the rooms.
    public private(set) var showsSecretsInMemory = false
    /// The room whose page is open, as the list had it last.
    private var openRow: RoomRow?

    @ObservationIgnored private let strip: StripModel
    /// The snapshot is held, not what is drawn: a fold shows at once and lets no newer list in.
    @ObservationIgnored private var hold = ListHold(RoomListSnapshot.none)
    @ObservationIgnored private var secrets = ListHold(false)
    @ObservationIgnored private var isTouched = false
    @ObservationIgnored private var isMoving = false
    @ObservationIgnored private var folds = FoldMemory()
    /// Somebody is signed in: without a session no list is taken.
    @ObservationIgnored private var isOpen = false

    /// `strip` stands still together with the list.
    init(strip: StripModel) {
        self.strip = strip
    }

    public var content: ListContent { ListRules.content(shown, wanted: "") }

    public func toggle(_ sectionId: String) {
        guard isOpen else { return }
        folds.toggle(sectionId)
        draw()
    }

    /// Whether secrets are only in memory. The line comes and goes when the list may change.
    public func offer(secretsInMemory: Bool) {
        if secrets.offer(secretsInMemory) { drawSecrets() }
    }

    /// A finger anywhere on the list or the strip, from its first touch: a button says "pressed" 0.15 s later,
    /// and the lines may have moved under the finger by then. Its end is told after what the tap did.
    public func touch(_ down: Bool) {
        isTouched = down && isOpen
        holdChanged()
    }

    public func scroll(_ moving: Bool) {
        isMoving = moving && isOpen
        holdChanged()
    }

    /// When the list is no longer in front: an end that never comes would hold it for good.
    public func letGo() {
        isTouched = false
        isMoving = false
        holdChanged()
    }

    /// The room of an open page. Its row may be missing only because nothing is loaded.
    public func place(_ rid: String) -> RoomPlace {
        if let row = row(rid) { return .shown(row) }
        if latest.loaded, latest.revision > 0, SpokenRules.said(latest.filter) == nil { return .gone }
        if let openRow, openRow.rid == rid { return .shown(openRow) }
        return .waiting
    }

    /// In the newest list.
    func row(_ rid: String) -> RoomRow? { latest.sections.row(rid) }

    /// Nil: no room's page is open.
    func open(_ row: RoomRow?) {
        openRow = row
    }

    enum Session { case same, left, entered, replaced }

    /// Before the state is shown. When it is not the same session any more nothing of the last user stays.
    func take(_ state: AccountSnapshot) -> Session {
        let user = state.me?.userId
        let isIn = state.phase == .signedIn || state.phase == .suspended
        let isOther = user != nil && folds.user != nil && user != folds.user
        let wasOpen = isOpen
        if wasOpen, !isIn || isOther { drop() }
        isOpen = isIn
        if isIn, let user, user != folds.user {
            folds.signedIn(user)
            draw()
        }
        if !wasOpen { return isIn ? .entered : .same }
        return isIn ? (isOther ? .replaced : .same) : .left
    }

    /// The lists come in their order.
    func take(_ list: RoomListSnapshot) {
        guard isOpen else { return }
        latest = list
        if let openRow, let row = row(openRow.rid) { self.openRow = row }
        if hold.offer(list) { draw() }
    }

    func close() {
        letGo()
        isOpen = false
    }

    private func drop() {
        letGo()
        hold = ListHold(.none)
        latest = .none
        openRow = nil
        folds.signedOut()
        draw()
    }

    private func holdChanged() {
        let held = isMoving || isTouched
        guard held != hold.isHeld else { return }
        if hold.hold(held) { draw() }
        if secrets.hold(held) { drawSecrets() }
        strip.hold(held)
    }

    private func drawSecrets() {
        if showsSecretsInMemory != secrets.shown { showsSecretsInMemory = secrets.shown }
    }

    private func draw() {
        shown = RoomListView(hold.shown, folded: folds.folded)
    }
}

extension RoomListModel: CustomReflectable {
    /// `dump` would print the rooms.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
