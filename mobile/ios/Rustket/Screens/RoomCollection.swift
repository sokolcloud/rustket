import RustketCore
import RustketKit
import SwiftUI
import UIKit

/// The list of the rooms. A `List` jumps when its lines change; this one keeps its place by `AnchorRules`.
struct RoomCollection: UIViewControllerRepresentable, Unprinted {
    let head: [HeadLine]
    let items: [RoomItem]
    let drawing: RowDrawing
    /// How much of the list's upper end lies under the strip.
    let covered: CGFloat
    /// How much of its lower end lies under a short message.
    var coveredBelow: CGFloat = 0
    let texts: Texts
    var avatars: AvatarSource?
    let rooms: RoomListModel
    let retry: @MainActor () -> Void
    /// A tap on a line. It decides itself whether the list is in front.
    let act: @MainActor (RoomItem) -> Void

    func makeUIViewController(context: Context) -> RoomCollectionController { RoomCollectionController(self) }

    func updateUIViewController(_ controller: RoomCollectionController, context: Context) {
        controller.update.show(in: controller) { [weak controller] in controller?.show(self) }
    }

    static func dismantleUIViewController(_ controller: RoomCollectionController, coordinator: ()) {
        controller.update.drop()
        controller.letGo()
    }
}

/// What the collection view knows of a line; UIKit may print it.
private struct LineKey: Hashable, Sendable, Unprinted {
    let id: String
}

private enum Line: Equatable, Unprinted {
    case head(HeadLine)
    case item(RoomItem)

    var key: LineKey {
        switch self {
        case .head(.strip): return LineKey(id: "h:strip")
        case .head(.secrets): return LineKey(id: "h:secrets")
        case .item(let item): return LineKey(id: item.id)
        }
    }
}

/// How the lines stand on screen before something changes.
private struct Standing: Unprinted {
    let keys: [LineKey]
    var seen: [SeenLine]
    let atTop: Bool

    /// What keeps its place among the new lines.
    func anchor(_ new: [LineKey]) -> ListAnchor {
        AnchorRules.anchor(old: keys.map(\.id), new: new.map(\.id), seen: seen, atTop: atTop)
    }
}

final class RoomCollectionController: UIViewController, UICollectionViewDelegate {
    let update = AfterUpdate()
    private var shown: RoomCollection
    private lazy var list = makeList()
    private var source: UICollectionViewDiffableDataSource<Int, LineKey>?
    private var lines: [LineKey: Line] = [:]
    private var keys: [LineKey] = []
    /// The list has been on screen: before that nothing of it is measured.
    private var isPlaced = false
    private var lastTopInset: CGFloat = 0
    /// The text has another size, and the lines get their new heights only in the layouts that follow: how they
    /// stood before. The anchor is put back after each layout until nothing changes any more.
    private var resized: Standing?
    private var settling: CADisplayLink?
    /// The height of the content and the offset in the last frame, and for how many frames they have stayed.
    private var settled = (height: CGFloat(0), offset: CGFloat(0), frames: 0)
    private var settlesUntil: CFTimeInterval = 0
    private var isPutting = false
    /// Grows with each other `RowDrawing`; a cell that was made before and not on screen has an older one.
    private var drawing = 0
    private var drawnWith: [LineKey: Int] = [:]

    private var isTouched = false
    private var touchEnded: ContinuousClock.Instant?
    /// UIKit may tell of a tap when the end of its touch has been told.
    private var isTap: Bool { isTouched || touchEnded.map { $0.duration(to: .now) < .seconds(1) } ?? false }
    /// The finger that is down has opened or folded something.
    private var hasActed = false
    /// The line that the finger came down on. "Highlighted" comes later, when a list that was on its way may
    /// have taken its place.
    private var pressed: LineKey?
    /// Ends a scroll whose end is never told. Nil: no scroll goes on.
    private var watch: Task<Void, Never>?

    init(_ shown: RoomCollection) {
        self.shown = shown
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
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self, UITraitLegibilityWeight.self]) {
            (self: Self, _) in
            // The lines still stand as they were.
            let standing = self.resized ?? self.standing
            self.list.collectionViewLayout.invalidateLayout()
            self.put(standing.anchor(self.keys))
            self.settle(standing)
        }
        showLines(redrawn: false)
        showCovered()
    }

    override func viewIsAppearing(_ animated: Bool) {
        super.viewIsAppearing(animated)
        // Under another screen the lines got no heights of the new text size.
        if let resized { settle(resized) }
        guard !isPlaced else { return }
        list.layoutIfNeeded()
        isPlaced = true
        list.contentOffset.y = -topInset
    }

    override func viewWillLayoutSubviews() {
        super.viewWillLayoutSubviews()
        update.now()
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        guard let resized, !isPutting, view.window != nil else { return }
        put(resized.anchor(keys))
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        letGo()
    }

    /// The list is not in front any more: ends of a touch or a scroll can stay away for good.
    func letGo() {
        watch?.cancel()
        watch = nil
        isTouched = false
        // What has not settled goes on at the return.
        settling?.invalidate()
        settling = nil
        shown.rooms.letGo()
    }

    func show(_ next: RoomCollection) {
        let before = shown
        shown = next
        guard isViewLoaded else { return }
        let redrawn = next.drawing != before.drawing
        // The lines first: their place is measured from the old inset.
        if redrawn || next.items != before.items || next.head != before.head { showLines(redrawn: redrawn) }
        showCovered()
    }

    // The place: `AnchorRules` says which line stays and where to scroll

    private var topInset: CGFloat { list.adjustedContentInset.top }

    private var room: ScrollRoom {
        ScrollRoom(
            content: list.contentSize.height, list: list.bounds.height, topInset: topInset,
            bottomInset: list.adjustedContentInset.bottom)
    }

    /// How far the list is pulled past an end by a scroll that goes on.
    private var pull: CGFloat {
        watch == nil || resized != nil ? 0 : AnchorRules.pull(list.contentOffset.y, in: room)
    }

    private var standing: Standing {
        guard isPlaced else { return Standing(keys: keys, seen: [], atTop: true) }
        let top = list.contentOffset.y + topInset
        let seen = list.indexPathsForVisibleItems.sorted().compactMap { path -> SeenLine? in
            guard keys.indices.contains(path.item), let frame = list.layoutAttributesForItem(at: path)?.frame
            else { return nil }
            return SeenLine(id: keys[path.item].id, top: frame.minY - top, bottom: frame.maxY - top)
        }
        return Standing(
            keys: keys, seen: seen, atTop: AnchorRules.isAtTop(list.contentOffset.y, topInset: topInset))
    }

    private func showLines(redrawn: Bool) {
        var new: [LineKey: Line] = [:]
        var newKeys: [LineKey] = []
        // UIKit ends the app over two equal keys.
        for line in shown.head.map(Line.head) + shown.items.map(Line.item) where new[line.key] == nil {
            new[line.key] = line
            newKeys.append(line.key)
        }
        var changed = Set(newKeys.filter { lines[$0] != nil && lines[$0] != new[$0] })
        if redrawn {
            drawing += 1
            // The others are drawn anew when they come on screen.
            changed.formUnion(
                list.indexPathsForVisibleItems.compactMap { source?.itemIdentifier(for: $0) }
                    .filter { new[$0] != nil })
        }
        guard newKeys != keys || !changed.isEmpty else { return }

        // Between two text sizes the lines stand nowhere: then as before.
        let anchor = (resized ?? standing).anchor(newKeys)
        let pull = pull
        keys = newKeys
        lines = new
        drawnWith = drawnWith.filter { new[$0.key] != nil }
        var snapshot = NSDiffableDataSourceSnapshot<Int, LineKey>()
        snapshot.appendSections([0])
        snapshot.appendItems(newKeys)
        snapshot.reconfigureItems(newKeys.filter(changed.contains))
        // Never animated: UIKit would then keep a line of its own choice. A pulled list goes to its end by this.
        source?.apply(snapshot, animatingDifferences: false)
        put(anchor, pull: pull)
    }

    /// Scrolls so that the anchor lies where it lay.
    private func put(_ anchor: ListAnchor, pull: CGFloat = 0) {
        guard isPlaced else { return }
        isPutting = true
        defer { isPutting = false }
        // Lines that come on screen by this get their real height only then and push the anchor away again.
        for _ in 1...4 {
            list.layoutIfNeeded()
            let y = AnchorRules.offset(anchor, line: frame(anchor), in: room, pull: pull)
            if abs(list.contentOffset.y - y) < 0.5 { return }
            if resized != nil {
                // Where the content has got shorter than the offset UIKit scrolls to its end: this stops it.
                list.setContentOffset(CGPoint(x: list.contentOffset.x, y: y), animated: false)
            } else {
                list.contentOffset.y = y
            }
        }
    }

    private func settle(_ standing: Standing) {
        endSettling()
        resized = standing
        settled.frames = 0
        settlesUntil = CACurrentMediaTime() + 1
        guard view.window != nil else { return }
        let link = CADisplayLink(target: self, selector: #selector(frameCame))
        link.add(to: .main, forMode: .common)
        settling = link
    }

    /// Also when a finger or a scroll takes the list elsewhere.
    private func endSettling() {
        // It keeps the controller.
        settling?.invalidate()
        settling = nil
        resized = nil
    }

    @objc private func frameCame() {
        let (height, offset) = (list.contentSize.height, list.contentOffset.y)
        let isSame = height == settled.height && offset == settled.offset
        settled = (height, offset, isSame ? settled.frames + 1 : 0)
        if settled.frames == 3 || CACurrentMediaTime() > settlesUntil { endSettling() }
    }

    private func frame(_ anchor: ListAnchor) -> CGRect? {
        guard case .line(let id, _, _) = anchor, let item = keys.firstIndex(of: LineKey(id: id)) else { return nil }
        return list.layoutAttributesForItem(at: IndexPath(item: item, section: 0))?.frame
    }

    private func showCovered() {
        let inset = UIEdgeInsets(top: shown.covered, left: 0, bottom: shown.coveredBelow, right: 0)
        guard inset != list.contentInset else { return }
        let (offset, old, pull) = (list.contentOffset.y, topInset, pull)
        list.contentInset = inset
        list.verticalScrollIndicatorInsets = inset
        guard isPlaced else { return }
        if let seen = resized?.seen {
            // Measured from the inset.
            let by = old - topInset
            resized?.seen = seen.map { SeenLine(id: $0.id, top: $0.top + by, bottom: $0.bottom + by) }
        }
        let y = AnchorRules.offset(offset, oldTopInset: old, in: room, pull: pull)
        // Setting it ends a scroll that goes on.
        if list.contentOffset.y != y { list.contentOffset.y = y }
    }

    /// The bar has another height: at the very top the first line stays below it.
    func scrollViewDidChangeAdjustedContentInset(_ scrollView: UIScrollView) {
        let old = lastTopInset
        lastTopInset = topInset
        guard isPlaced, !list.isDragging, AnchorRules.isAtTop(list.contentOffset.y, topInset: old) else { return }
        list.contentOffset.y = -topInset
    }

    // The cells

    private func makeList() -> UICollectionView {
        var layout = UICollectionLayoutListConfiguration(appearance: .plain)
        layout.itemSeparatorHandler = { [weak self] path, separator in
            var separator = separator
            separator.topSeparatorVisibility = .hidden
            separator.bottomSeparatorVisibility = self?.hasSeparator(below: path.item) == true ? .visible : .hidden
            return separator
        }
        let list = UICollectionView(
            frame: .zero, collectionViewLayout: UICollectionViewCompositionalLayout.list(using: layout))
        list.delegate = self
        list.accessibilityIdentifier = "rooms.list"
        // Under the lines and as large as the list: it covers the strip's place too.
        let place = TouchWatch.Place()
        place.touches.held = { [weak self, weak place] point in
            self?.touch(point != nil, at: point.flatMap { place?.convert($0, to: self?.list) })
        }
        list.backgroundView = place
        let cell = UICollectionView.CellRegistration<UICollectionViewListCell, LineKey> { [weak self] cell, _, key in
            self?.draw(key, in: cell)
        }
        source = UICollectionViewDiffableDataSource(collectionView: list) { list, path, key in
            list.dequeueConfiguredReusableCell(using: cell, for: path, item: key)
        }
        return list
    }

    /// Between two rooms only.
    private func hasSeparator(below item: Int) -> Bool {
        func isRoom(_ item: Int) -> Bool {
            guard keys.indices.contains(item), case .item(.room)? = lines[keys[item]] else { return false }
            return true
        }
        return isRoom(item) && isRoom(item + 1)
    }

    private func draw(_ key: LineKey, in cell: UICollectionViewCell) {
        guard let line = lines[key] else { return }
        drawnWith[key] = drawing
        let (shown, texts) = (shown, shown.texts)
        cell.contentConfiguration = UIHostingConfiguration {
            Group {
                switch line {
                case .head(let head):
                    HeadLineView(line: head) { [weak self] in self?.shown.retry() }
                case .item(let item):
                    RoomLine(item: item, drawing: shown.drawing) { [weak self] in self?.act(key) }
                }
            }
            .environment(\.texts, texts)
            .environment(\.avatars, shown.avatars)
        }
        .margins(.all, 0)
        // From iOS 26 on a cell of a list has a least height of UIKit's own.
        .minSize(width: 0, height: 0)
    }

    func collectionView(
        _ collectionView: UICollectionView, willDisplay cell: UICollectionViewCell, forItemAt path: IndexPath
    ) {
        guard let key = source?.itemIdentifier(for: path), drawnWith[key] != drawing else { return }
        draw(key, in: cell)
    }

    // The tap

    private func touch(_ down: Bool, at point: CGPoint?) {
        isTouched = down
        touchEnded = down ? nil : .now
        if down {
            endSettling()
            hasActed = false
            pressed = point.flatMap(list.indexPathForItem(at:)).flatMap { source?.itemIdentifier(for: $0) }
        } else {
            // A line that was moved or taken away under the finger can stay pressed.
            for cell in list.visibleCells where cell.isHighlighted { cell.isHighlighted = false }
        }
        shown.rooms.touch(down)
    }

    /// The one way of a finger, a keyboard and VoiceOver; once for each touch.
    private func act(_ key: LineKey) {
        guard case .item(let item)? = lines[key], !(isTap && hasActed) else { return }
        hasActed = true
        // It decides whether nothing covers the list.
        shown.act(item)
    }

    private func isItem(_ path: IndexPath) -> Bool {
        guard let key = source?.itemIdentifier(for: path), case .item? = lines[key] else { return false }
        return true
    }

    func collectionView(_ collectionView: UICollectionView, shouldHighlightItemAt path: IndexPath) -> Bool {
        isItem(path)
    }

    func collectionView(_ collectionView: UICollectionView, shouldSelectItemAt path: IndexPath) -> Bool {
        isItem(path)
    }

    func collectionView(_ collectionView: UICollectionView, didSelectItemAt path: IndexPath) {
        collectionView.deselectItem(at: path, animated: false)
        // Of the line that was touched, or of none.
        guard let key = source?.itemIdentifier(for: path), !isTap || pressed == key else { return }
        act(key)
    }

    // The scroll

    private func scroll(_ moving: Bool) {
        shown.rooms.scroll(moving)
        watch?.cancel()
        watch = nil
        guard moving else { return }
        endSettling()
        // Not every end is told: a scroll to the top that a finger stops has none.
        watch = Task { [weak self] in
            var before: CGFloat?
            while true {
                do { try await Task.sleep(for: .seconds(1)) } catch { return }
                guard let self else { return }
                let offset = list.contentOffset.y
                if !list.isDragging, !list.isDecelerating, offset == before { return scroll(false) }
                before = offset
            }
        }
    }

    func scrollViewWillBeginDragging(_ scrollView: UIScrollView) { scroll(true) }

    func scrollViewDidEndDragging(_ scrollView: UIScrollView, willDecelerate: Bool) {
        if !willDecelerate { scroll(false) }
    }

    func scrollViewDidEndDecelerating(_ scrollView: UIScrollView) { scroll(false) }

    func scrollViewDidEndScrollingAnimation(_ scrollView: UIScrollView) { scroll(false) }

    func scrollViewShouldScrollToTop(_ scrollView: UIScrollView) -> Bool {
        // At the top already nothing would tell the end.
        guard !AnchorRules.isAtTop(list.contentOffset.y, topInset: topInset) else { return false }
        scroll(true)
        return true
    }

    func scrollViewDidScrollToTop(_ scrollView: UIScrollView) { scroll(false) }
}

extension RoomCollectionController: CustomReflectable {
    /// `dump` would print the rooms.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
