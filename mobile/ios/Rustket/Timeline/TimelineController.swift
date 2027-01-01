import RustketKit
import SwiftUI
import UIKit

/// The list of a room's messages, oldest first. What a person reads stays where it is, by `TimelineAnchor`,
/// whatever comes above or below.
final class TimelineController: UIViewController, UICollectionViewDelegate {
    /// Who moves the list.
    enum Movement { case none, finger, fling, app }

    private struct Kept: Unprinted {
        /// The list and the text that a place belongs to.
        struct Look: Equatable {
            let size: CGSize
            let text: UIContentSizeCategory
        }

        let id: String
        var top: CGFloat
        /// As it stood when the person went away: they come back to that, whatever sizes there were meanwhile.
        let first: (look: Look, top: CGFloat, height: CGFloat, free: ClosedRange<CGFloat>)
        /// The room may never open: what comes next ends it.
        var isLoose = false
    }

    /// Told after each layout in which the top line is on screen, with the number of the lines that are laid out.
    var topShown: ((Int) -> Void)?
    /// Told how the lines of an epoch stand when the list goes off the screen.
    var leaves: ((TimelineHold?, UInt64) -> Void)?

    /// No line of the Kit has these ids. The note is the last line of all.
    static let endId = "end"
    static let noteId = "end.note"

    let layout = TimelineLayout()
    /// Tells the room's reading what stands before the person's eyes.
    private(set) lazy var witness = TimelineWitness(self) { [unowned self] in
        list.isTracking ? list.panGestureRecognizer.location(in: nil).y : nil
    }
    private(set) lazy var list = makeList()
    private(set) var menu: RowMenu?
    /// Set with the list.
    var source: UICollectionViewDiffableDataSource<Int, TimelineKey>?
    private(set) var drawing: TimelineDrawing
    /// The one whose lines are laid out.
    private(set) var shown: RustketKit.TimelineView?
    /// What stands below the newest message as the list's last lines.
    private(set) var end: RoomEnd?
    private var endRevision: UInt64 = 0
    private var noteRevision: UInt64 = 0
    /// Where the list begins.
    private let start: TimelineHold
    /// The list has been on screen: before that nothing of it is measured.
    private(set) var isPlaced = false
    private var isPutting = false
    /// There is no room for the list: it shows nothing and tells nothing.
    var isCovered = false {
        didSet {
            guard isCovered != oldValue else { return }
            loadViewIfNeeded()
            list.isHidden = isCovered
            if isCovered { menu?.close() }
            witness.isCovered = isCovered
            witness.tellPlace()
            tellTop()
            watch()
        }
    }
    /// The line that a link or a quote led to, by its id.
    var lit: String? {
        didSet {
            guard lit != oldValue else { return }
            let fades = !UIAccessibility.isReduceMotionEnabled
            for id in [oldValue, lit].compactMap(\.self) { cell(id)?.light(id == lit, fades: fades) }
        }
    }
    /// Where the list goes once the finger that rests on it is lifted.
    private var held: RustketKit.ScrollTarget?
    /// While a locked room opens, the line that stays where it is, by its upper edge.
    private var kept: Kept?
    /// The line it went to last, and its offset then, until something else moves it.
    private var went: (line: String, offset: CGFloat)?
    /// How often a line was drawn into a cell: what the list costs, on any phone.
    var cellsDrawn = 0
    private(set) var movement = Movement.none {
        didSet {
            if movement != .none { kept = nil }
            watch()
        }
    }
    /// What covers the list's lower end is still on its way on screen, and the list with it.
    var isUnderWay: () -> Bool = { false }
    /// The list has gone where its reading wanted it, at once or when the finger was lifted.
    var hasGone: () -> Void = {}
    /// The menu of a message opens; the keyboard still stands.
    var menuComes: () -> Void = {}

    /// The list or the text has another size, and the lines get their heights only in the layouts that follow:
    /// how they stood before.
    private var resized: (standing: TimelineStanding, follows: Bool)?
    private var resizeEnds: CFTimeInterval = 0
    /// Runs until nothing changes any more.
    private var link: CADisplayLink?
    /// The last frame; `since`: the time of the last change, `still`: for how many frames there was none.
    private var last = (offset: CGFloat(0), content: CGFloat(0), since: CFTimeInterval(0), still: 0)
    private var lastInsets = UIEdgeInsets.zero

    /// `place`: how the same lines stood when another list showed them.
    init(_ drawing: TimelineDrawing, place: TimelineHold? = nil) {
        self.drawing = drawing
        start = place ?? .bottom
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    override func loadView() { view = list }

    override func viewDidLoad() {
        super.viewDidLoad()
        setContentScrollView(list)
        menu = RowMenu(self)
        layout.isMoving = { [weak self] in self.map { $0.movement != .none } ?? false }
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self, UITraitLegibilityWeight.self]) {
            (self: Self, _) in
            self.resize()
            self.layout.invalidateLayout()
        }
    }

    override func viewIsAppearing(_ animated: Bool) {
        super.viewIsAppearing(animated)
        #if DEBUG
            FrameFile.current?.follow(self)
        #endif
        lastInsets = list.adjustedContentInset
        if !isPlaced {
            isPlaced = true
            open { start == .bottom ? newest() : start }
            tellTop()
        }
        watch()
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        witness.appeared { [weak self] in self?.watch() }
        watch()
    }

    override func viewWillTransition(to size: CGSize, with coordinator: any UIViewControllerTransitionCoordinator) {
        super.viewWillTransition(to: size, with: coordinator)
        resize()
        witness.isTurning = true
        coordinator.animate(alongsideTransition: nil) { [weak self] _ in
            self?.witness.isTurning = false
            self?.watch()
        }
    }

    override func viewSafeAreaInsetsDidChange() {
        super.viewSafeAreaInsetsDidChange()
        layout.invalidateLayout()
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        guard !isPutting else { return }
        if resized != nil { putResized() } else { comeBack() }
        tellTop()
        watch()
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        if isPlaced, let shown {
            leaves?(old.follows ? .bottom : TimelineAnchor.hold(old.standing, new: shown.lines), shown.epoch)
        }
        kept = nil
        // Ends of a movement can stay away for good.
        movement = .none
        stopWatching()
        menu?.close()
        witness.disappears()
    }

    /// The list goes off the screen for good. Its menu goes first, while it still has a window.
    func goes() {
        menu?.close()
        witness.goes()
    }

    // The lines

    /// In another epoch the list opens anew at its end.
    func show(_ view: RustketKit.TimelineView, _ drawing: TimelineDrawing? = nil, end: RoomEnd? = nil) {
        let isRedrawn = drawing.map { $0 != self.drawing } ?? false
        if let drawing { self.drawing = drawing }
        let isOtherEnd = end != self.end
        guard isRedrawn || isOtherEnd || view.number != shown?.number else { return }
        loadViewIfNeeded()
        let old = shown
        let isLaidOut = isRedrawn || isOtherEnd || view.lines != old?.lines || view.epoch != old?.epoch
        // This layout tells of its top: that of the old lines, under their own number.
        if isLaidOut { UIView.performWithoutAnimation { list.layoutIfNeeded() } }
        shown = view
        let isNewNote = self.end?.more == nil && end?.more != nil
        if end?.first != self.end?.first { endRevision += 1 }
        if end?.more != self.end?.more { noteRevision += 1 }
        self.end = end
        guard isLaidOut else {
            // The same lines under another number.
            tellTop()
            return watch()
        }
        var lines = view.lines
        if let last = lines.last {
            func add(_ id: String, _ revision: UInt64) {
                lines.append(TimelineLine(id: id, revision: revision, atMs: last.atMs, isMessage: false))
            }
            if end?.first != nil { add(Self.endId, endRevision) }
            if end?.more != nil { add(Self.noteId, noteRevision) }
        }
        let isNew = view.epoch != old?.epoch
        // A tap holds its line once, not whenever the same lines are drawn again.
        let tapped = view.number != old?.number ? view.tapped : nil
        // While the line's cell is still there.
        let next = self.drawing.acts.stop(from: old?.lines, to: lines, isOver: isPresentedOver) { [unowned self] in
            cell($0).map(Say.stands) ?? false
        }
        let isNewer = lines.last(where: \.isMessage)?.id != old?.lines.last(where: \.isMessage)?.id
        if isNew || tapped != nil || isNewer && kept?.isLoose == true { kept = nil }
        UIView.performWithoutAnimation {
            let old = self.old
            let stays = keptHold(in: lines) ?? TimelineAnchor.hold(old.standing, new: lines, tapped: tapped)
            var hold = isNew ? .bottom : stays ?? .bottom
            let follows = tapped == nil && old.follows
            // Whoever reads why nobody can write goes on with it.
            if isNewNote, !isNew, !follows, old.standing.isAtBottom, layout.table.index(of: Self.endId) != nil {
                hold = .line(id: Self.endId, edge: .bottom, at: free.upperBound)
            }
            let pull = isNew ? 0 : pull
            var snapshot = NSDiffableDataSourceSnapshot<Int, TimelineKey>()
            snapshot.appendSections([0])
            snapshot.appendItems(lines.map { TimelineKey(id: $0.id) })
            snapshot.reconfigureItems(
                lines.filter { line in
                    layout.table.index(of: line.id).map { isRedrawn || layout.table.lines[$0] != line } ?? false
                }.map { TimelineKey(id: $0.id) })
            layout.table.show(lines)
            // Now, not by the layout's `targetContentOffset`: a fling would lose most of a frame by that. And not
            // only afterwards: cells would be made for a place where the list does not stay.
            if isPlaced {
                list.contentOffset.y = offset(follows && hold != .bottom ? newestEnd : hold, pull: pull)
            }
            source?.apply(snapshot, animatingDifferences: false)
            if isNew {
                open { newest() }
                // Of a turn or a text size under way: the layouts that follow hold the end, not the old place.
                if resized != nil { resized = (standing, isAtNewest()) }
            } else if resized != nil {
                putResized()
            } else if follows {
                put { newest() }
            } else {
                put(hold, pull: pull)
            }
        }
        let stop = tapped ?? self.drawing.acts.stop(from: old?.lines, to: lines) ?? next
        if let stop, let cell = cell(stop) { Say.changed(cell) }
        menu?.linesChanged()
        tellTop()
        watch()
    }

    /// For a test: how many lines have been measured.
    var heightsKnown: Int { layout.table.lines.indices.count(where: layout.table.isMeasured) }

    /// The line at this place of the list.
    func line(_ item: Int) -> TimelineLine? {
        layout.table.lines.indices.contains(item) ? layout.table.lines[item] : nil
    }

    private func tellTop() {
        guard isPlaced, !isCovered, view.window != nil, let shown, let top = shown.topIndex,
            layout.frame(top).maxY > list.contentOffset.y + list.adjustedContentInset.top
        else { return }
        topShown?(shown.number)
    }

    // What lies over the list

    /// How much of the list's ends what lies over it covers. The lines do not move for it, but the newest one, when it
    /// was to be seen, and one that the list has gone to (the bar goes by that) are not covered.
    /// `lift`: so much higher than its place all of the list stood on screen until now, and does no longer. Tells how
    /// far the line that is held, or the newest one, has moved in the list by this, downwards.
    @discardableResult
    func cover(top: CGFloat, bottom: CGFloat, lift: CGFloat = 0) -> CGFloat {
        loadViewIfNeeded()
        guard top != list.contentInset.top || bottom != list.contentInset.bottom || lift != 0 else { return 0 }
        // The keyboard comes: the newest message goes with it where it was to be seen.
        if bottom > list.contentInset.bottom, kept?.isLoose == true { kept = nil }
        let old = self.old
        var hold =
            isPlaced
            ? TimelineAnchor.hold(old.standing, new: layout.table.lines, resized: resized != nil) : nil
        var mark = newestMessage
        if let kept, let own = keptHold(in: layout.table.lines) {
            hold = own
            mark = layout.table.index(of: kept.id)
        } else if !old.follows, case .line(let id, let edge, let at) = hold {
            hold = .line(id: id, edge: edge, at: at - lift)
            mark = layout.table.index(of: id)
        }
        let place = mark.map { layout.frame($0).maxY - list.contentOffset.y }
        let pull = pull
        let went = went.flatMap { abs($0.offset - list.contentOffset.y) < 0.5 ? $0.line : nil }
        isPutting = true
        UIView.performWithoutAnimation {
            list.contentInset = UIEdgeInsets(top: top, left: 0, bottom: bottom, right: 0)
            list.verticalScrollIndicatorInsets = list.contentInset
            lastInsets = list.adjustedContentInset
            layout.invalidateLayout()
            isPutting = false
            if resized != nil {
                putResized()
            } else if old.follows {
                put { newest() }
            } else {
                put(hold ?? .bottom, pull: pull)
                if let hold = went.flatMap(again) { put(hold) }
                self.went = went.map { ($0, list.contentOffset.y) }
            }
        }
        watch()
        return mark.map { layout.frame($0).maxY - list.contentOffset.y - (place ?? 0) } ?? 0
    }

    var followsNewest: Bool { old.follows }

    /// The bars of the system have another height, or a message has come at the lower end.
    func scrollViewDidChangeAdjustedContentInset(_ scrollView: UIScrollView) {
        let old = lastInsets
        lastInsets = list.adjustedContentInset
        guard isPlaced, !isPutting, old != lastInsets else { return }
        let wasAtBottom = movement == .none && TimelineAnchor.isAtBottom(list.contentOffset.y, in: room(old))
        let wasAtNewest = isAtNewest(old)
        layout.invalidateLayout()
        if resized == nil, let own = keptHold(in: layout.table.lines) {
            UIView.performWithoutAnimation { put(own) }
        } else if resized == nil, wasAtBottom || wasAtNewest {
            UIView.performWithoutAnimation { put { wasAtNewest ? newest() : .bottom } }
        }
    }

    // The place

    private func room(_ insets: UIEdgeInsets) -> ScrollRoom {
        ScrollRoom(
            content: layout.collectionViewContentSize.height, list: list.bounds.height, topInset: insets.top,
            bottomInset: insets.bottom)
    }

    private var room: ScrollRoom { room(list.adjustedContentInset) }
    private var free: ClosedRange<CGFloat> { list.free(list.adjustedContentInset) }

    /// How far the list is pulled past an end by a movement that goes on.
    private var pull: CGFloat {
        movement == .none ? 0 : AnchorRules.pull(list.contentOffset.y, in: room)
    }

    private var standing: TimelineStanding {
        guard isPlaced else { return TimelineStanding(lines: [], free: free, isAtBottom: true) }
        let offset = list.contentOffset.y
        return TimelineStanding(
            lines: layout.standing(from: offset, to: offset + list.bounds.height), free: free,
            isAtBottom: movement == .none && TimelineAnchor.isAtBottom(offset, in: room))
    }

    /// How the lines stood before a change that begins now, or before the one that still goes on.
    private var old: (standing: TimelineStanding, follows: Bool) {
        resized ?? (standing, kept == nil && isAtNewest())
    }

    // A locked room that opens

    /// The person goes to unlock the room: all its rows grow, in several steps, and this line stays where it is until
    /// they have. `line`: the one that was tapped; nil: the first that is seen whole. The end of the list stays instead
    /// where that is what they saw, but for a line above the newest message.
    func keeps(_ line: String?) {
        kept = nil
        guard isPlaced, !isCovered, resized == nil, movement == .none else { return }
        let standing = standing
        if followsNewest, line == nil || line == newestMessage.map({ layout.table.lines[$0].id }) { return }
        let own = line.map { id in standing.lines.first { $0.line.id == id } } ?? standing.anchor
        kept = own.map {
            Kept(id: $0.line.id, top: $0.top, first: (look, $0.top, $0.bottom - $0.top, standing.free))
        }
        went = nil
    }

    /// `opens`: the room may still open; `waits`: some of its rows never will; `mayWait`: nobody knows which it is.
    func keepsOn(opens: Bool, waits: Bool, mayWait: Bool) {
        guard kept != nil, resized == nil else { return }
        if !opens || waits || !hasLockedLine { kept = nil } else { kept?.isLoose = mayWait }
    }

    private var look: Kept.Look {
        Kept.Look(size: list.bounds.size, text: traitCollection.preferredContentSizeCategory)
    }

    /// With another size of the list or the text.
    private func resizedHold() -> TimelineHold? {
        guard let kept, let line = layout.table.index(of: kept.id) else { return nil }
        let (old, hold) = (kept.first, TimelineHold.line(id: kept.id, edge: .top, at: kept.first.top))
        return old.look == look
            ? hold : TimelineAnchor.hold(hold, from: (old.height, old.free), to: (layout.table.height(line), free))
    }

    private var hasLockedLine: Bool { standing.lines.contains { message($0.line.id)?.face.isLocked == true } }

    private func keptHold(in lines: [TimelineLine]) -> TimelineHold? {
        guard let kept, lines.contains(where: { $0.id == kept.id }) else { return nil }
        return .line(id: kept.id, edge: .top, at: kept.top)
    }

    private func offset(_ hold: TimelineHold, pull: CGFloat) -> CGFloat {
        var line: CGRect?
        if case .line(let id, _, _) = hold { line = layout.table.index(of: id).map(layout.frame) }
        return TimelineAnchor.offset(hold, line: line, in: room, pull: pull)
    }

    /// Nothing is measured yet: one line after the other, only as many as are seen. Any of them can be a long one.
    private func open(_ hold: () -> TimelineHold) {
        guard isPlaced else { return }
        isPutting = true
        layout.opens(true)
        var known = -1
        for _ in 1...60 {
            // Before the lines are made: they would be made for where the list stands now.
            list.contentOffset.y = offset(hold(), pull: 0)
            list.layoutIfNeeded()
            let shown = layout.lines(from: list.contentOffset.y, to: list.contentOffset.y + list.bounds.height)
            let now = shown.filter(layout.table.isMeasured).count
            if now == shown.count, now == known { break }
            known = now
        }
        layout.opens(false)
        list.contentOffset.y = offset(hold(), pull: 0)
        isPutting = false
        put(hold)
    }

    /// Scrolls so that what is held lies where it lay.
    private func put(_ hold: TimelineHold, pull: CGFloat = 0) { put(pull: pull) { hold } }

    private func put(pull: CGFloat = 0, _ hold: () -> TimelineHold) {
        guard isPlaced else { return }
        isPutting = true
        defer { isPutting = false }
        // Lines that come on screen by this get their height only then.
        for _ in 1...6 {
            list.layoutIfNeeded()
            let y = offset(hold(), pull: pull)
            if abs(list.contentOffset.y - y) < 0.5 { return }
            list.contentOffset.y = y
        }
    }

    /// Nobody moves the list, and it stands past its end: somebody else has scrolled it. Apple's audit of the text
    /// sizes does so, back to a place from when the lines were higher, and nothing would be on screen.
    private func comeBack() {
        guard isPlaced, movement == .none, list.contentOffset.y > offset(.bottom, pull: 0) + 1 else { return }
        UIView.performWithoutAnimation { put(.bottom) }
    }

    // Where the reading wants the list

    /// Goes there at once, past lines that nobody has measured, once for each number. A finger that moves the list
    /// keeps it; one that rests on it is waited for.
    func go(to target: RustketKit.ScrollTarget?) {
        if target == nil { held = nil }
        guard let target = witness.takes(target) else { return }
        held = target
        goOn()
    }

    private func goOn() {
        guard let target = held else { return }
        let place = target.place
        defer { watch() }
        if witness.finger() != nil, movement != .finger { return }
        held = nil
        guard isPlaced, !isCovered, movement != .finger, !witness.isMenuUp else { return }
        var line = newestMessage.map { layout.table.lines[$0].id }
        if case .line(let id) = place { line = layout.table.index(of: id).map { _ in id } }
        guard let line else { return }
        kept = nil
        UIView.performWithoutAnimation {
            // A fling would go on from there.
            list.setContentOffset(list.contentOffset, animated: false)
            movement = .none
            if place == .newest || drawn(line)?.isWhole(in: free) != true {
                open { place == .newest ? newest() : reveal(line) }
                if resized != nil { resized = (standing, isAtNewest()) }
            }
            went = place == .newest ? nil : (line, list.contentOffset.y)
        }
        if target.isAsked, let cell = cell(line) { Say.changed(cell) }
        hasGone()
    }

    /// The line that it went to, whole again. None once it is gone, and under a finger.
    private func again(_ id: String) -> TimelineHold? {
        guard !list.isTracking, let top = drawn(id)?.again(in: free) else { return nil }
        return .line(id: id, edge: .top, at: top)
    }

    private func drawn(_ id: String) -> RevealedLine? {
        guard resized == nil, let index = layout.table.index(of: id), isDrawn(index) else { return nil }
        let frame = layout.frame(index)
        return RevealedLine(top: frame.minY - list.contentOffset.y, row: frame.height, divider: divider(above: index))
    }

    /// The height of the line over the first unread message.
    private func divider(above index: Int) -> CGFloat {
        guard index > 0, case .divider? = shown?.item(layout.table.lines[index - 1].id) else { return 0 }
        return layout.table.height(index - 1)
    }

    /// The list's end; where the last lines leave the newest message no room there, the end of the one before, as if
    /// the note were not there, and then the message's own end.
    private func newest() -> TimelineHold {
        let last = layout.table.lines.count - 1
        guard let message = newestMessage, message < last else { return .bottom }
        for index in (message + 1...last).reversed() {
            // Each line has to come on screen once: its height decides.
            guard isKnown(index) else { return lineEnd(index) }
            let below = message + 1...index
            if below.allSatisfy(isKnown),
                RevealPlace.showsNewestAtEnd(
                    area: free.upperBound - free.lowerBound, row: layout.table.height(message),
                    below: below.reduce(0) { $0 + layout.table.height($1) })
            {
                return lineEnd(index)
            }
        }
        return newestEnd
    }

    private func isKnown(_ index: Int) -> Bool { layout.table.isMeasured(index) || isDrawn(index) }

    private var newestMessage: Int? { layout.table.lines.lastIndex(where: \.isMessage) }

    /// The newest message ends where the free area ends.
    private var newestEnd: TimelineHold { newestMessage.map(lineEnd) ?? .bottom }

    /// The line ends where the free area ends.
    private func lineEnd(_ index: Int) -> TimelineHold {
        let lines = layout.table.lines
        return index == lines.count - 1 ? .bottom : .line(id: lines[index].id, edge: .bottom, at: free.upperBound)
    }

    /// The list shows the newest message at its end, with these insets or those it has, or would if it had any room: it
    /// goes on doing so. Not where somebody has gone further down, to read a high last line.
    func isAtNewest(_ insets: UIEdgeInsets? = nil) -> Bool {
        guard isPlaced, movement == .none, let newestMessage else { return false }
        let insets = insets ?? list.adjustedContentInset
        let (frame, offset) = (layout.frame(newestMessage), list.contentOffset.y)
        return FollowRules.follows(
            top: frame.minY - offset, bottom: frame.maxY - offset, in: list.free(insets),
            isAtBottom: TimelineAnchor.isAtBottom(offset, in: room(insets)) || isAboveNote(insets))
    }

    /// The line above the note ends where these insets begin: the list's end but for the note.
    private func isAboveNote(_ insets: UIEdgeInsets) -> Bool {
        // Of the lines that are laid out: `end` can be newer.
        guard layout.table.index(of: Self.noteId) != nil, let index = layout.table.index(of: Self.endId) else {
            return false
        }
        let below = layout.frame(index).maxY - list.contentOffset.y - list.free(insets).upperBound
        return abs(below) <= TimelineAnchor.nearEnd
    }

    private func reveal(_ id: String) -> TimelineHold {
        guard let index = layout.table.index(of: id) else { return .bottom }
        let top = RevealPlace.top(
            area: free.upperBound - free.lowerBound, row: layout.table.height(index), divider: divider(above: index))
        return .line(id: id, edge: .top, at: free.lowerBound + top)
    }

    /// The line has its cell and its height.
    private func isDrawn(_ index: Int) -> Bool {
        let path = IndexPath(item: index, section: 0)
        guard let cell = list.cellForItem(at: path) else { return false }
        guard !layout.table.isMeasured(index) else { return true }
        // After a turn UIKit does not ask a cell again whose height stays the same.
        guard let place = layout.layoutAttributesForItem(at: path) else { return false }
        return layout.confirms(index, cell.preferredLayoutAttributesFitting(place).size.height)
    }

    /// True once nothing more has to be told.
    private func tellReading(at time: CFTimeInterval) -> Bool {
        if held == nil, movement == .none || movement == .fling { witness.ended() }
        guard let shown else { return true }
        let (offset, free) = (list.contentOffset.y, free)
        let isDrawn = layout.lines(from: offset + free.lowerBound, to: offset + free.upperBound).allSatisfy(isDrawn)
        let isSettled = witness.sees(
            TimelineWitness.Look(
                time: time, number: shown.number, viewing: shown.viewing, standing: standing, offset: offset,
                isDrawn: isDrawn, isMovedByApp: movement == .app || resized != nil || isUnderWay())
        ) { [layout] in layout.table.index(of: $0).map { layout.frame($0).minY } }
        return isSettled && !witness.isInTransition
    }

    // Another size

    private func resize() {
        guard isPlaced else { return }
        resized = old
        resizeEnds = CACurrentMediaTime() + 1
        watch()
    }

    private func putResized() {
        guard let resized else { return }
        put {
            if let own = resizedHold() { return own }
            if resized.follows { return newest() }
            guard let hold = TimelineAnchor.hold(resized.standing, new: layout.table.lines, resized: true),
                case .line(let id, _, _) = hold, let old = resized.standing.lines.first(where: { $0.line.id == id }),
                let new = layout.table.index(of: id)
            else { return .bottom }
            return TimelineAnchor.hold(
                hold, from: (old.bottom - old.top, resized.standing.free), to: (layout.table.height(new), free))
        }
    }

    // The menu of a message

    /// It takes hold of the list as a finger does. False: the list is not on screen.
    func menuOpens(_ menu: AnyObject) -> Bool {
        guard witness.menuOpens(menu) else { return false }
        held = nil
        menuComes()
        watch()
        return true
    }

    // Frame by frame, until all is still

    private func watch() {
        if movement != .none { went = nil }
        last.still = 0
        guard link == nil, isPlaced, view.window != nil else { return }
        last.since = CACurrentMediaTime()
        let link = CADisplayLink(target: self, selector: #selector(frameCame))
        link.add(to: .main, forMode: .common)
        self.link = link
    }

    private func stopWatching() {
        // It keeps the controller.
        link?.invalidate()
        link = nil
    }

    @objc private func frameCame(_ link: CADisplayLink) {
        // What was changed since the last layout is not told of as if it stood there.
        list.layoutIfNeeded()
        let (offset, content) = (list.contentOffset.y, layout.collectionViewContentSize.height)
        let now = CACurrentMediaTime()
        let isSame = offset == last.offset && content == last.content
        last = isSame ? (offset, content, last.since, last.still + 1) : (offset, content, now, 0)
        if list.isTracking || movement == .finger || last.still >= 3 || now > resizeEnds {
            if resized != nil, case .line(_, _, let top)? = resizedHold() { kept?.top = top }
            resized = nil
        }
        // Not every end is told: a scroll to the top that a finger stops has none.
        if movement != .none, !list.isTracking, !list.isDragging, !list.isDecelerating, now - last.since > 1 {
            movement = .none
        }
        goOn()
        let isTold = tellReading(at: link.targetTimestamp)
        // Nobody tells when a finger that has not moved the list is lifted.
        if !isTold, witness.finger() != nil { last.still = 0 }
        // A line that never gets its height must not keep this running.
        let isMoving = movement != .none || witness.isInTransition || isUnderWay()
        if last.still >= (isTold ? 3 : 60), held == nil, !isMoving { stopWatching() }
    }

    // The scroll

    func scrollViewDidScroll(_ scrollView: UIScrollView) { watch() }

    func scrollViewWillBeginDragging(_ scrollView: UIScrollView) {
        movement = .finger
        held = nil
        witness.touched()
        witness.dragged()
    }

    func scrollViewDidEndDragging(_ scrollView: UIScrollView, willDecelerate: Bool) {
        movement = willDecelerate ? .fling : .none
    }

    func scrollViewDidEndDecelerating(_ scrollView: UIScrollView) { movement = .none }

    /// Nothing here scrolls so: somebody else has, without a finger on the glass, and reads there.
    func scrollViewDidEndScrollingAnimation(_ scrollView: UIScrollView) {
        kept = nil
        movement = .none
    }

    func scrollViewShouldScrollToTop(_ scrollView: UIScrollView) -> Bool {
        // At the top already nothing would tell the end.
        guard !AnchorRules.isAtTop(list.contentOffset.y, topInset: list.adjustedContentInset.top) else { return false }
        movement = .app
        witness.begins()
        return true
    }

    func scrollViewDidScrollToTop(_ scrollView: UIScrollView) { movement = .none }
}

extension TimelineController: CustomReflectable {
    /// `dump` would print the messages.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
