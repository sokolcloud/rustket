import RustketKit
import UIKit

/// The line over the field, and under it the bars of the quotes, or that of an edit: one area, which scrolls where not
/// all of it has room.
final class HostedLine: UIScrollView {
    /// What is to be in sight, also when there is another height for it: until a finger scrolls.
    enum Aim: Equatable {
        case line
        /// By the id of its message.
        case bar(String)
    }

    /// Whether the line has room, if there is one. The bars have it whenever the area has a height.
    var isLineShown = false {
        didSet {
            guard isLineShown != oldValue else { return }
            line.isHidden = !isLineShown
            setNeedsLayout()
        }
    }
    let line = HostedView()
    private(set) var bars: [QuoteBar] = []
    /// The button of a bar was tapped, in time.
    var removes: (_ id: String) -> Void = { _ in }
    /// The button in the line was tapped.
    var cancels: () -> Void = {}
    /// The other one.
    var unlocks: () -> Void = {}
    /// The parts have their places, or were scrolled.
    var placed: () -> Void = {}

    /// For a test.
    var now: () -> ContinuousClock.Instant = { .now }
    /// When a button here was tapped last, or a bar took another's place by itself, as the draft's quote does once an edit
    /// is saved. The next bar has its button under the same finger then.
    private var movedAt: ContinuousClock.Instant?

    private var aim: Aim?
    private var isAiming = false
    /// As it was laid out last. The line has no id.
    private var places: [Place] = []
    private var laidOut = CGSize.zero

    private struct Place: Equatable {
        let id: String?
        let y: CGFloat
    }

    init() {
        super.init(frame: .zero)
        contentInsetAdjustmentBehavior = .never
        // A tap on the clock is the list's.
        scrollsToTop = false
        alwaysBounceVertical = false
        line.isHidden = true
        addSubview(line)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    // What it shows

    func show(_ new: ComposerValue.Line?) {
        line.show(
            ComposerLineView(line: new) { [weak self] in
                guard let self else { return }
                movedAt = now()
                cancels()
            } act: { [weak self] in
                self?.unlocks()
            })
        // Another line has to be aimed at anew.
        if aim == .line { aim = nil }
        setNeedsLayout()
    }

    func show(_ new: [ComposerValue.Bar]) {
        if zip(bars, new).contains(where: { $0.value.id != $1.id }) { movedAt = now() }
        let old = Dictionary(uniqueKeysWithValues: bars.map { ($0.value.id, $0) })
        bars = new.enumerated().map { index, value in
            let bar = old[value.id] ?? QuoteBar { [weak self] in self?.remove($0) }
            bar.show(value, number: index + 1)
            return bar
        }
        let ids = Set(new.map(\.id))
        for (id, bar) in old where !ids.contains(id) { bar.removeFromSuperview() }
        for bar in bars where bar.superview == nil { addSubview(bar) }
        setNeedsLayout()
    }

    /// Nil: whatever is in sight stays there.
    func aim(at new: Aim?) {
        aim = new
        isAiming = new != nil
        setNeedsLayout()
    }

    private func remove(_ id: String) {
        let now = now()
        if let movedAt, now - movedAt < QuestionGate.delay { return }
        movedAt = now
        removes(id)
    }

    // The places

    func lineHeight(width: CGFloat) -> CGFloat { line.size(width: width).height.rounded(.up) }

    /// By the traits of the area, which a new bar does not have yet.
    func barHeight(_ index: Int, width: CGFloat) -> CGFloat {
        bars[index].height(width: width, traitCollection)
    }

    /// So much of a bar has to be in sight for it to be seen: less than the least one has.
    private static let seen: CGFloat = 24

    /// The ids of the bars that can be seen where they stand now.
    var inSight: [String] {
        guard !isHidden, window != nil else { return [] }
        return bars.filter { $0.frame.intersection(bounds).height >= Self.seen }.map(\.value.id)
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        defer { placed() }
        if isTracking || isDragging { aim = nil }
        let (at, area) = (contentOffset.y, bounds.size)
        var new: [Place] = []
        var end: CGFloat = 0
        func put(_ view: UIView, _ id: String?, _ height: CGFloat) {
            view.frame = CGRect(x: 0, y: end, width: area.width, height: height)
            new.append(Place(id: id, y: end))
            end += height
        }
        if isLineShown { put(line, nil, lineHeight(width: area.width)) }
        for index in bars.indices { put(bars[index], bars[index].value.id, barHeight(index, width: area.width)) }
        let size = CGSize(width: area.width, height: end)
        if contentSize != size { contentSize = size }
        isScrollEnabled = end > area.height
        guard isAiming || new != places || area != laidOut else { return }
        let wanted = aimed(from: at, height: area.height) ?? kept(at, new)
        (isAiming, places, laidOut) = (false, new, area)
        let offset = CGPoint(x: 0, y: max(0, min(wanted ?? end, end - area.height)))
        if contentOffset != offset { contentOffset = offset }
        // Nothing else shows that there are more.
        if isScrollEnabled, window != nil { flashScrollIndicators() }
    }

    /// Nil: nothing is to be in sight, or it is not there.
    private func aimed(from at: CGFloat, height: CGFloat) -> CGFloat? {
        switch aim {
        case .line?: return isLineShown ? 0 : nil
        case .bar(let id)?:
            guard let place = bars.first(where: { $0.value.id == id })?.frame else { return nil }
            // Of one that is too high its beginning.
            return min(max(at, place.maxY - height), place.minY)
        case nil: return nil
        }
    }

    /// The uppermost part in sight stays where it is. If it has gone, the next one comes to its place. Nil: there is none.
    private func kept(_ at: CGFloat, _ new: [Place]) -> CGFloat? {
        guard at > 0, let top = places.lastIndex(where: { $0.y <= at }) else { return 0 }
        let next = places[top...].lazy.compactMap { old in new.first { $0.id == old.id } }.first
        return next.map { $0.y + at - places[top].y }
    }

    /// A finger that comes down on a button can scroll, too.
    override func touchesShouldCancel(in view: UIView) -> Bool { true }

    override var accessibilityElements: [Any]? {
        get { (isLineShown ? [line] : []) + bars }
        set {}
    }
}

extension HostedLine: CustomReflectable {
    /// `dump` would print the quotes.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// One quote, or the message that is edited: a stroke, whose it is, its beginning, and the button that takes it away. A
/// tap beside the button does nothing.
final class QuoteBar: UIView {
    private(set) var value = ComposerValue.Bar(id: String(), title: String(), excerpt: nil, remove: String())
    /// One stop by ear.
    let words = UIView()
    let button = UIButton(type: .system)

    private let title = QuietLabel()
    private let excerpt = QuietLabel()
    private let stroke = UIView()
    private var known: (width: CGFloat, traits: UITraitCollection, height: CGFloat)?

    /// The least height, and the button's.
    private static let least: CGFloat = 44
    /// Above and below the words.
    private static let gap: CGFloat = 6
    private static let strokeSide: CGFloat = 16
    private static let wordsSide: CGFloat = 27
    /// "Send" stands as far from the side.
    private static let side: CGFloat = 8

    init(_ removes: @escaping (_ id: String) -> Void) {
        super.init(frame: .zero)
        for part in [stroke, words, button] { addSubview(part) }
        for label in [title, excerpt] {
            label.numberOfLines = 0
            words.addSubview(label)
        }
        // A name can be very long. By ear it is whole.
        title.lineBreakMode = .byTruncatingTail
        excerpt.textColor = UIColor(resource: .secondaryText)
        stroke.backgroundColor = UIColor(resource: .secondaryText)
        stroke.layer.cornerRadius = 1.5
        words.isAccessibilityElement = true
        words.accessibilityTraits = .staticText
        button.setImage(UIImage(systemName: "xmark"), for: .normal)
        button.tintColor = UIColor(resource: .secondaryText)
        button.addAction(
            UIAction { [weak self] _ in if let self { removes(value.id) } }, for: .primaryActionTriggered)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    func show(_ new: ComposerValue.Bar, number: Int) {
        accessibilityIdentifier = new.isEdit ? "edit.bar" : nil
        words.accessibilityIdentifier = new.isEdit ? "edit.words" : "composer.quote.\(number)"
        button.accessibilityIdentifier = new.isEdit ? "edit.cancel" : "composer.quote.\(number).remove"
        guard new != value else { return }
        value = new
        title.numberOfLines = new.isEdit ? 0 : 2
        (title.text, excerpt.text) = (new.title, new.excerpt)
        words.accessibilityLabel = new.spoken
        button.accessibilityLabel = new.remove
        known = nil
        setNeedsLayout()
    }

    func height(width: CGFloat, _ traits: UITraitCollection) -> CGFloat {
        if let known, known.width == width, known.traits == traits { return known.height }
        let font = UIFont.preferredFont(forTextStyle: .footnote, compatibleWith: traits)
        (title.font, excerpt.font) = (font, font)
        let symbol = UIFontMetrics(forTextStyle: .body).scaledValue(for: 15, compatibleWith: traits)
        button.setPreferredSymbolConfiguration(
            UIImage.SymbolConfiguration(pointSize: min(24, symbol), weight: .medium), forImageIn: .normal)
        let (one, two) = parts(width: width)
        let height = max(Self.least, (one + two + 2 * Self.gap).rounded(.up))
        known = (width, traits, height)
        setNeedsLayout()
        return height
    }

    private func wordsWidth(_ width: CGFloat) -> CGFloat { max(0, width - Self.wordsSide - Self.least - Self.side) }

    private func parts(width: CGFloat) -> (title: CGFloat, excerpt: CGFloat) {
        let most = CGSize(width: wordsWidth(width), height: .greatestFiniteMagnitude)
        return (title.sizeThatFits(most).height, value.excerpt == nil ? 0 : excerpt.sizeThatFits(most).height)
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let (width, height) = (wordsWidth(bounds.width), bounds.height)
        let (one, two) = parts(width: bounds.width)
        stroke.frame = CGRect(x: Self.strokeSide, y: Self.gap, width: 3, height: max(0, height - 2 * Self.gap))
        words.frame = CGRect(x: Self.wordsSide, y: 0, width: width, height: height)
        let top = max(0, (height - one - two) / 2)
        title.frame = CGRect(x: 0, y: top, width: width, height: one)
        excerpt.frame = CGRect(x: 0, y: top + one, width: width, height: two)
        // At the beginning of a high one, which is what is seen of it first.
        button.frame = CGRect(
            x: bounds.width - Self.side - Self.least, y: 0, width: Self.least, height: Self.least)
    }

    override var accessibilityElements: [Any]? {
        get { [words, button] }
        set {}
    }
}

/// UIKit's own description holds the text.
private final class QuietLabel: UILabel {
    override var description: String { "\(Self.self)" }
}

extension QuoteBar: CustomReflectable {
    /// `dump` would print the quote.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
