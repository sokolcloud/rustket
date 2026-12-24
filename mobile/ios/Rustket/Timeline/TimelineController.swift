import RustketKit
import SwiftUI
import UIKit

/// The list of a room's messages, oldest first. What a person reads stays where it is, by `TimelineAnchor`,
/// whatever comes above or below.
final class TimelineController: UIViewController, UICollectionViewDelegate {
    /// Who moves the list.
    enum Movement { case none, finger, fling, app }

    /// What the collection view knows of a line; UIKit may print it.
    private struct LineKey: Hashable, Sendable, Unprinted {
        let id: String
    }

    /// Told after each layout in which the top line is on screen, with the number of the lines that are laid out.
    var topShown: ((Int) -> Void)?
    /// Told how the lines of an epoch stand when the list goes off the screen.
    var leaves: ((TimelineHold?, UInt64) -> Void)?

    /// No line of the Kit has this id.
    private static let endId = "end"

    private let layout = TimelineLayout()
    private lazy var list = makeList()
    private var source: UICollectionViewDiffableDataSource<Int, LineKey>?
    private(set) var drawing: TimelineDrawing
    /// The one whose lines are laid out.
    private var shown: RustketKit.TimelineView?
    /// What stands below the newest message as the list's last line.
    private var end: RoomEnd?
    private var endRevision: UInt64 = 0
    /// Where the list begins.
    private let start: TimelineHold
    /// The list has been on screen: before that nothing of it is measured.
    private var isPlaced = false
    private var isPutting = false
    /// There is no room for the list: it shows nothing and tells nothing.
    var isCovered = false {
        didSet {
            guard isCovered != oldValue else { return }
            loadViewIfNeeded()
            list.isHidden = isCovered
            tellTop()
        }
    }
    /// How often a line was drawn into a cell: what the list costs, on any phone.
    private(set) var cellsDrawn = 0
    private(set) var movement = Movement.none { didSet { watch() } }

    /// The list or the text has another size, and the lines get their heights only in the layouts that follow:
    /// how they stood before.
    private var resized: TimelineStanding?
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

    override func loadView() {
        view = list
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        setContentScrollView(list)
        layout.isMoving = { [weak self] in self.map { $0.movement != .none } ?? false }
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (self: Self, _) in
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
            open(start)
            tellTop()
        }
        watch()
    }

    override func viewWillTransition(to size: CGSize, with coordinator: any UIViewControllerTransitionCoordinator) {
        super.viewWillTransition(to: size, with: coordinator)
        resize()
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
        if isPlaced, let shown { leaves?(TimelineAnchor.hold(resized ?? standing, new: shown.lines), shown.epoch) }
        // Ends of a movement can stay away for good.
        movement = .none
        stopWatching()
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
        if isOtherEnd {
            self.end = end
            endRevision += 1
        }
        guard isLaidOut else { return }
        var lines = view.lines
        if end != nil, let last = lines.last {
            lines.append(TimelineLine(id: Self.endId, revision: endRevision, atMs: last.atMs, isMessage: false))
        }
        let isNew = view.epoch != old?.epoch
        // A tap holds its line once, not whenever the same lines are drawn again.
        let tapped = view.number != old?.number ? view.tapped : nil
        UIView.performWithoutAnimation {
            let hold =
                isNew
                ? .bottom : TimelineAnchor.hold(resized ?? standing, new: lines, tapped: tapped) ?? .bottom
            let pull = isNew ? 0 : pull
            var snapshot = NSDiffableDataSourceSnapshot<Int, LineKey>()
            snapshot.appendSections([0])
            snapshot.appendItems(lines.map { LineKey(id: $0.id) })
            snapshot.reconfigureItems(
                lines.filter { line in
                    layout.table.index(of: line.id).map { isRedrawn || layout.table.lines[$0] != line } ?? false
                }.map { LineKey(id: $0.id) })
            layout.table.show(lines)
            // Now, not by the layout's `targetContentOffset`: a fling would lose most of a frame by that. And not
            // only afterwards: cells would be made for a place where the list does not stay.
            if isPlaced { list.contentOffset.y = offset(hold, pull: pull) }
            source?.apply(snapshot, animatingDifferences: false)
            if isNew {
                open(hold)
                // Of a turn or a text size under way: the layouts that follow hold the end, not the old place.
                if resized != nil { resized = standing }
            } else if resized != nil {
                putResized()
            } else {
                put(hold, pull: pull)
            }
        }
        if let tapped, let cell = cell(tapped) { Say.changed(cell) }
        tellTop()
        watch()
    }

    /// The line at this place of the list.
    func line(_ item: Int) -> TimelineLine? {
        layout.table.lines.indices.contains(item) ? layout.table.lines[item] : nil
    }

    private func cell(_ id: String) -> UICollectionViewCell? {
        layout.table.index(of: id).flatMap { list.cellForItem(at: IndexPath(item: $0, section: 0)) }
    }

    private func tellTop() {
        guard isPlaced, !isCovered, view.window != nil, let shown, !shown.lines.isEmpty,
            layout.frame(0).maxY > list.contentOffset.y + list.adjustedContentInset.top
        else { return }
        topShown?(shown.number)
    }

    // What lies over the list

    /// How much of the list's upper and lower end is covered by what lies over it. The lines do not move for it,
    /// but the newest one is not covered from below when it was to be seen.
    func cover(top: CGFloat, bottom: CGFloat) {
        loadViewIfNeeded()
        guard top != list.contentInset.top || bottom != list.contentInset.bottom else { return }
        let hold = isPlaced ? TimelineAnchor.hold(resized ?? standing, new: layout.table.lines) : nil
        let pull = pull
        isPutting = true
        list.contentInset = UIEdgeInsets(top: top, left: 0, bottom: bottom, right: 0)
        list.verticalScrollIndicatorInsets = list.contentInset
        lastInsets = list.adjustedContentInset
        layout.invalidateLayout()
        isPutting = false
        UIView.performWithoutAnimation { if resized != nil { putResized() } else { put(hold ?? .bottom, pull: pull) } }
        watch()
    }

    /// The bars of the system have another height, or a message has come at the lower end.
    func scrollViewDidChangeAdjustedContentInset(_ scrollView: UIScrollView) {
        let old = lastInsets
        lastInsets = list.adjustedContentInset
        guard isPlaced, !isPutting, old != lastInsets else { return }
        let wasAtBottom = movement == .none && TimelineAnchor.isAtBottom(list.contentOffset.y, in: room(old))
        layout.invalidateLayout()
        if resized == nil, wasAtBottom { UIView.performWithoutAnimation { put(.bottom) } }
    }

    // The place

    private func room(_ insets: UIEdgeInsets) -> ScrollRoom {
        ScrollRoom(
            content: layout.collectionViewContentSize.height, list: list.bounds.height, topInset: insets.top,
            bottomInset: insets.bottom)
    }

    private var room: ScrollRoom { room(list.adjustedContentInset) }

    private var free: ClosedRange<CGFloat> {
        let insets = list.adjustedContentInset
        return insets.top...max(insets.top, list.bounds.height - insets.bottom)
    }

    /// How far the list is pulled past an end by a movement that goes on.
    private var pull: CGFloat {
        movement == .none ? 0 : AnchorRules.pull(list.contentOffset.y, in: room)
    }

    private var standing: TimelineStanding {
        guard isPlaced else { return TimelineStanding(lines: [], free: free, isAtBottom: true) }
        let offset = list.contentOffset.y
        var shown = layout.lines(from: offset, to: offset + list.bounds.height)
        let all = layout.table.lines
        if !shown.isEmpty, !all[shown].contains(where: \.isMessage) {
            if let next = all[shown.upperBound...].firstIndex(where: \.isMessage) {
                shown = shown.lowerBound..<next + 1
            } else if let last = all[..<shown.lowerBound].lastIndex(where: \.isMessage) {
                shown = last..<shown.upperBound
            }
        }
        let lines = shown.map { index in
            let frame = layout.frame(index)
            return TimelineStanding.Line(
                layout.table.lines[index], top: frame.minY - offset, bottom: frame.maxY - offset)
        }
        return TimelineStanding(
            lines: lines, free: free,
            isAtBottom: movement == .none && TimelineAnchor.isAtBottom(offset, in: room))
    }

    private func offset(_ hold: TimelineHold, pull: CGFloat) -> CGFloat {
        var line: CGRect?
        if case .line(let id, _, _) = hold { line = layout.table.index(of: id).map(layout.frame) }
        return TimelineAnchor.offset(hold, line: line, in: room, pull: pull)
    }

    /// Nothing is measured yet: one line after the other, only as many as are seen. Any of them can be a long one.
    private func open(_ hold: TimelineHold) {
        guard isPlaced else { return }
        isPutting = true
        layout.opens(true)
        var known = -1
        for _ in 1...60 {
            // Before the lines are made: they would be made for where the list stands now.
            list.contentOffset.y = offset(hold, pull: 0)
            list.layoutIfNeeded()
            let shown = layout.lines(from: list.contentOffset.y, to: list.contentOffset.y + list.bounds.height)
            let now = shown.filter(layout.table.isMeasured).count
            if now == shown.count, now == known { break }
            known = now
        }
        layout.opens(false)
        list.contentOffset.y = offset(hold, pull: 0)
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

    // Another size

    private func resize() {
        guard isPlaced else { return }
        resized = resized ?? standing
        resizeEnds = CACurrentMediaTime() + 1
        watch()
    }

    private func putResized() {
        guard let resized else { return }
        put {
            guard let hold = TimelineAnchor.hold(resized, new: layout.table.lines),
                case .line(let id, _, _) = hold, let old = resized.lines.first(where: { $0.line.id == id }),
                let new = layout.table.index(of: id)
            else { return .bottom }
            return TimelineAnchor.hold(
                hold, from: (old.bottom - old.top, resized.free), to: (layout.table.height(new), free))
        }
    }

    // Frame by frame, until all is still

    private func watch() {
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

    @objc private func frameCame() {
        let (offset, content) = (list.contentOffset.y, layout.collectionViewContentSize.height)
        let now = CACurrentMediaTime()
        if offset != last.offset || content != last.content {
            last = (offset, content, now, 0)
        } else {
            last.still += 1
        }
        if list.isTracking || movement == .finger || last.still >= 3 || now > resizeEnds { resized = nil }
        // Not every end is told: a scroll to the top that a finger stops has none.
        if movement != .none, !list.isTracking, !list.isDragging, !list.isDecelerating, now - last.since > 1 {
            movement = .none
        }
        if last.still >= 3, movement == .none { stopWatching() }
    }

    // The scroll

    func scrollViewDidScroll(_ scrollView: UIScrollView) { watch() }

    func scrollViewWillBeginDragging(_ scrollView: UIScrollView) { movement = .finger }

    func scrollViewDidEndDragging(_ scrollView: UIScrollView, willDecelerate: Bool) {
        movement = willDecelerate ? .fling : .none
    }

    func scrollViewDidEndDecelerating(_ scrollView: UIScrollView) { movement = .none }

    func scrollViewDidEndScrollingAnimation(_ scrollView: UIScrollView) { movement = .none }

    func scrollViewShouldScrollToTop(_ scrollView: UIScrollView) -> Bool {
        // At the top already nothing would tell the end.
        guard !AnchorRules.isAtTop(list.contentOffset.y, topInset: list.adjustedContentInset.top) else { return false }
        movement = .app
        return true
    }

    func scrollViewDidScrollToTop(_ scrollView: UIScrollView) { movement = .none }

    // The cells

    private func makeList() -> UICollectionView {
        let list = UICollectionView(frame: .zero, collectionViewLayout: layout)
        list.delegate = self
        list.alwaysBounceVertical = true
        list.allowsSelection = false
        list.backgroundColor = .systemBackground
        list.accessibilityIdentifier = "timeline"
        let cell = UICollectionView.CellRegistration<TimelineCell, LineKey> { [weak self] cell, _, key in
            self?.draw(key.id, in: cell)
        }
        source = UICollectionViewDiffableDataSource(collectionView: list) { list, path, key in
            list.dequeueConfiguredReusableCell(using: cell, for: path, item: key)
        }
        return list
    }

    private func draw(_ id: String, in cell: UICollectionViewCell) {
        cellsDrawn += 1
        if id == Self.endId, let end {
            cell.contentConfiguration = UIHostingConfiguration { [texts = drawing.texts] in
                RoomEndLine(end: end).environment(\.texts, texts)
            }
            .margins(.all, 0)
            .minSize(width: 0, height: 0)
            return
        }
        guard let line = layout.table.index(of: id).map({ layout.table.lines[$0] }), let item = shown?.item(id)
        else {
            cell.contentConfiguration = nil
            return
        }
        let drawing = drawing
        cell.contentConfiguration = UIHostingConfiguration {
            TimelineLineView(line: line, item: item, drawing: drawing)
                .environment(\.texts, drawing.texts)
                .environment(\.avatars, drawing.avatars)
        }
        .margins(.all, 0)
        // Else a line of one row of text can be higher than its text.
        .minSize(width: 0, height: 0)
    }
}

/// As wide as its column. By itself a cell in a layout of our own asks how high its text is in one long row.
private final class TimelineCell: UICollectionViewCell {
    override func preferredLayoutAttributesFitting(
        _ attributes: UICollectionViewLayoutAttributes
    ) -> UICollectionViewLayoutAttributes {
        let size = contentView.systemLayoutSizeFitting(
            CGSize(width: attributes.size.width, height: 0), withHorizontalFittingPriority: .required,
            verticalFittingPriority: .fittingSizeLevel)
        attributes.size.height = size.height
        return attributes
    }
}

extension TimelineController: CustomReflectable {
    /// `dump` would print the messages.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
