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
    /// Until when each room was read, by the newest list (`ReadElsewhere`).
    @ObservationIgnored private(set) var readUpTo: [String: Int64] = [:]
    /// What is typed into the search; nil: it is closed.
    public private(set) var searchText: String?
    /// Said once per text, after the answer to it is there. Nil: nothing to say.
    public private(set) var outcome: SearchOutcome?
    /// Whether the line about secrets that are only in memory stands above the rooms.
    public private(set) var showsSecretsInMemory = false
    /// What stands above the rooms about the encryption keys.
    public private(set) var banner: EncryptionBanner?
    /// The room whose page is open, as the list had it last.
    private var openRow: RoomRow?

    /// The rooms in which a text of the person's waits, by the store.
    @ObservationIgnored private var texts: Set<String> = []
    @ObservationIgnored private let strip: StripModel
    /// The snapshot is held, not what is drawn: a fold shows at once and lets no newer list in.
    @ObservationIgnored private var hold = ListHold(RoomListSnapshot.none)
    @ObservationIgnored private var secrets = ListHold(false)
    @ObservationIgnored private var banners = ListHold<EncryptionBanner?>(nil)
    @ObservationIgnored private var isTouched = false
    @ObservationIgnored private var isMoving = false
    @ObservationIgnored private var folds = FoldMemory()
    /// Of the lists of the open search: a fold from before must not hide a match.
    @ObservationIgnored private var searchFolds: Set<String> = []
    @ObservationIgnored private let filter: FilterSender
    @ObservationIgnored private let onSearch: @MainActor () -> Void
    /// The newest list without a filter.
    @ObservationIgnored private var whole = RoomListSnapshot.none
    @ObservationIgnored private var watch = OutcomeWatch()
    @ObservationIgnored private var outcomes = 0
    /// Somebody is signed in: without a session no list is taken.
    @ObservationIgnored private var isOpen = false

    /// `strip` stands still together with the list; `onSearch` runs when the search is opened.
    init(strip: StripModel, filter: FilterSender, onSearch: @escaping @MainActor () -> Void = {}) {
        self.strip = strip
        self.filter = filter
        self.onSearch = onSearch
    }

    public var content: ListContent {
        let content = ListRules.content(shown, wanted: searchText ?? "")
        // Before the first load there is nothing that could be searched.
        let isBlank = !shown.loaded && whole.sections.allSatisfy(\.rooms.isEmpty)
        return content == .nothingFound && isBlank ? .searching : content
    }

    public func toggle(_ sectionId: String) {
        guard isOpen else { return }
        if isSearched(hold.shown) {
            searchFolds.formSymmetricDifference([sectionId])
        } else {
            folds.toggle(sectionId)
        }
        draw()
    }

    // The search

    public func openSearch() {
        guard isOpen, searchText == nil else { return }
        searchFolds = []
        searchText = ""
        onSearch()
    }

    /// Does nothing while the search is closed.
    public func type(_ text: String) {
        guard isOpen, let old = searchText, text != old else { return }
        let isSame = SpokenRules.said(text) == SpokenRules.said(old)
        searchText = text
        if !isSame { search() }
    }

    /// The whole list shows again, with its own folds.
    public func closeSearch() {
        guard let old = searchText else { return }
        searchText = nil
        if SpokenRules.said(old) != nil { search() }
    }

    /// What is searched for, compared and sent by the one rule for blanks; nil: nothing.
    private var wanted: String? { searchText.flatMap(SpokenRules.said) }

    private func isSearched(_ list: RoomListSnapshot) -> Bool { SpokenRules.said(list.filter) != nil }

    /// The newest list for what is wanted; nil: it has not come yet.
    private var answer: RoomListSnapshot? {
        if SpokenRules.said(latest.filter) == wanted { return latest }
        return wanted == nil ? whole : nil
    }

    private func search() {
        filter.send(wanted ?? "")
        // The core sends no list again that has come already.
        if let answer, hold.offer(answer) { draw() } else { tell() }
    }

    private func tell() {
        let content = content
        let isSaid = watch.next(wanted, known: content == .rooms || content == .nothingFound)
        if isSaid {
            outcomes += 1
            let text =
                content == .rooms
                ? L10n.mobile_find_found(count: Int64(shown.roomCount)) : L10n.mobile_rooms_none_match
            outcome = SearchOutcome(id: outcomes, text: text)
        } else if outcome != nil, wanted == nil || content == .searching {
            outcome = nil
        }
    }

    /// Whether secrets are only in memory. The line comes and goes when the list may change.
    public func offer(secretsInMemory: Bool) {
        if secrets.offer(secretsInMemory) { drawSecrets() }
    }

    /// The same for what is told of the encryption keys, and whether its button takes a tap.
    public func offer(banner: EncryptionBanner?) { if banners.offer(banner) { drawBanner() } }

    /// They have the mark of a draft, also where the core knows of none. No line moves by it, so it waits for nothing.
    func offer(texts: Set<String>) {
        guard texts != self.texts else { return }
        self.texts = texts
        draw()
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
        if let row = latest.sections.row(rid) { return .shown(row) }
        if latest.loaded, latest.revision > 0, SpokenRules.said(latest.filter) == nil { return .gone }
        if let openRow, openRow.rid == rid { return .shown(openRow) }
        return .waiting
    }

    /// In the newest list for what is wanted.
    func row(_ rid: String) -> RoomRow? { answer?.sections.row(rid) }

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

    /// The lists come in their order. Whether a room was read until later than the list before said.
    @discardableResult
    func take(_ list: RoomListSnapshot) -> Bool {
        guard isOpen else { return false }
        latest = list
        let known = readUpTo
        readUpTo = ReadElsewhere.readUpTo(list)
        if !isSearched(list) { whole = list }
        if let openRow, let row = list.sections.row(openRow.rid) { self.openRow = row }
        // One for an older text is no answer.
        if SpokenRules.said(list.filter) == wanted, hold.offer(list) { draw() }
        return ReadElsewhere.isFurther(readUpTo, than: known)
    }

    func close() {
        letGo()
        filter.close()
        isOpen = false
    }

    private func drop() {
        letGo()
        hold = ListHold(.none)
        latest = .none
        readUpTo = [:]
        whole = .none
        openRow = nil
        closeSearch()
        folds.signedOut()
        draw()
    }

    private func holdChanged() {
        let held = isMoving || isTouched
        guard held != hold.isHeld else { return }
        if hold.hold(held) { draw() }
        if secrets.hold(held) { drawSecrets() }
        if banners.hold(held) { drawBanner() }
        strip.hold(held)
    }

    private func drawSecrets() {
        if showsSecretsInMemory != secrets.shown { showsSecretsInMemory = secrets.shown }
    }

    private func drawBanner() { if banner != banners.shown { banner = banners.shown } }

    private func draw() {
        shown = RoomListView(hold.shown, folded: isSearched(hold.shown) ? searchFolds : folds.folded, texts: texts)
        tell()
    }
}

extension RoomListModel: CustomReflectable {
    /// `dump` would print the rooms.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
