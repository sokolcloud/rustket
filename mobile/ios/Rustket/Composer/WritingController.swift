import RustketKit
import UIKit

/// The list of a room's messages with the field under it: the one owner of the keyboard. The list keeps the whole
/// height; what the composer and the keyboard cover is its lower inset.
final class WritingController: UIViewController {
    let timeline: TimelineController
    let field = MessageField()
    let sendButton = UIButton(type: .system)
    /// There while the keyboard is on screen: with a list of no height nobody could drag the keyboard down.
    let hideButton = UIButton(type: .system)
    /// Field and buttons. Its lower end is the keyboard's upper one.
    let composer = UIView()

    /// What lies over the upper end of the list, below the bars.
    private(set) var top: CGFloat = 0
    /// What lies over its lower end, above the composer.
    private var bottom: CGFloat = 0

    /// Told when what lies over the list has to give way, or can come back: field and button win.
    var topFits: ((Bool) -> Void)?
    private(set) var isTopShown = true

    /// Goes on behind the round corners of the keyboard and to the end of the screen.
    private let ground = UIView()
    /// Holds the list. Its layer moves all of the list on screen along with the composer; neither safe area nor scroll
    /// of the list know of it. The list itself always stands as with the least that covered it on the way: the lines
    /// at its upper end would be gone at once if it stood in its new place from the beginning.
    private let holder = UIView()
    /// From iOS 26 on the system blurs the list's upper end behind the bar within the list. While the list is moved
    /// that goes with it, and this stands in its place: else lines would run through the bar's title and the clock.
    private let upperCover = UIVisualEffectView(effect: UIBlurEffect(style: .systemChromeMaterial))
    /// How much higher than its place the list is to be on screen.
    private var lift: CGFloat = 0
    private var link: CADisplayLink?
    /// Of the composer's way on screen the list goes this share, set anew in each frame, one frame late: the system
    /// moves the composer by an animation that cannot be copied. Nil: the list goes by copies.
    private var share: CGFloat?
    /// For a test: no animation can be copied.
    var copiesNothing = false
    private(set) var isTurning = false
    private let slack = "slack"
    /// The composer's upper end: its animations are those of nothing else.
    private let edge = UIView()
    private let row = UIStackView()
    private var isFitting = false
    private lazy var fieldHeight = field.heightAnchor.constraint(equalToConstant: 44)

    init(_ timeline: TimelineController) {
        self.timeline = timeline
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    private var list: UIScrollView? { timeline.view as? UIScrollView }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        addChild(timeline)
        view.addSubview(holder)
        holder.addSubview(timeline.view)
        view.addSubview(upperCover)
        upperCover.isHidden = true
        upperCover.isUserInteractionEnabled = false
        timeline.didMove(toParent: self)
        timeline.isUnderWay = { [weak self] in self?.isUnderWay ?? false }
        timeline.hasGone = { [weak self] in self?.listHasGone() }
        list?.keyboardDismissMode = .interactive
        setContentScrollView(list)
        makeComposer()
        for part in [holder, upperCover, timeline.view, ground, composer, edge] {
            part?.translatesAutoresizingMaskIntoConstraints = false
        }
        NSLayoutConstraint.activate([
            holder.topAnchor.constraint(equalTo: view.topAnchor),
            holder.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            holder.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            holder.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            upperCover.topAnchor.constraint(equalTo: view.topAnchor),
            upperCover.bottomAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            upperCover.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            upperCover.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            timeline.view.topAnchor.constraint(equalTo: holder.topAnchor),
            timeline.view.bottomAnchor.constraint(equalTo: holder.bottomAnchor),
            timeline.view.leadingAnchor.constraint(equalTo: holder.leadingAnchor),
            timeline.view.trailingAnchor.constraint(equalTo: holder.trailingAnchor),
            ground.topAnchor.constraint(equalTo: composer.topAnchor),
            ground.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            ground.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            ground.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            edge.topAnchor.constraint(equalTo: composer.topAnchor),
            edge.heightAnchor.constraint(equalToConstant: 0),
            edge.widthAnchor.constraint(equalToConstant: 0),
            edge.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            composer.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor),
            composer.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor),
            composer.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor),
        ])
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (self: Self, _) in
            self.view.setNeedsLayout()
        }
    }

    private func makeComposer() {
        ground.backgroundColor = .systemBackground
        view.addSubview(ground)
        view.addSubview(composer)
        view.addSubview(edge)
        sendButton.setImage(UIImage(systemName: "arrow.up.circle.fill"), for: .normal)
        sendButton.accessibilityIdentifier = "composer.send"
        sendButton.addAction(UIAction { [weak self] _ in self?.field.send() }, for: .primaryActionTriggered)
        hideButton.setImage(UIImage(systemName: "keyboard.chevron.compact.down"), for: .normal)
        hideButton.accessibilityIdentifier = "composer.keyboard"
        hideButton.isHidden = true
        hideButton.addAction(
            UIAction { [weak self] _ in self?.field.resignFirstResponder() }, for: .primaryActionTriggered)
        field.changed = { [weak self] in self?.fieldChanged() }
        // In SwiftUI, after a turn, only the composer is laid out with its last width.
        field.widthChanged = { [weak self] in self?.view.setNeedsLayout() }
        for part in [hideButton, field, sendButton] { row.addArrangedSubview(part) }
        row.alignment = .bottom
        row.spacing = 4
        row.translatesAutoresizingMaskIntoConstraints = false
        composer.addSubview(row)
        NSLayoutConstraint.activate([
            row.topAnchor.constraint(equalTo: composer.topAnchor, constant: 4),
            row.bottomAnchor.constraint(equalTo: composer.bottomAnchor, constant: -4),
            row.leadingAnchor.constraint(equalTo: composer.leadingAnchor, constant: 8),
            row.trailingAnchor.constraint(equalTo: composer.trailingAnchor, constant: -8),
            fieldHeight,
        ])
        for button in [sendButton, hideButton] {
            NSLayoutConstraint.activate([
                button.widthAnchor.constraint(equalToConstant: 44), button.heightAnchor.constraint(equalToConstant: 44),
            ])
        }
        fieldChanged()
    }

    // The field

    private func fieldChanged() {
        sendButton.isEnabled = !field.isBlank
        // The field and the list get their new places in the same frame.
        guard viewIfLoaded?.window != nil else { return }
        UIView.performWithoutAnimation {
            // Before the text is laid out: a long one costs much, and would be laid out twice.
            _ = fitField()
            view.setNeedsLayout()
            view.layoutIfNeeded()
        }
    }

    // The places

    /// Below the bars and what lies over the list.
    var upperEnd: CGFloat { view.safeAreaInsets.top + (isTopShown ? top : 0) }

    private var keyboardTop: CGFloat { view.keyboardLayoutGuide.layoutFrame.minY }

    /// While the phone is turned the guide can still have the other height of the home indicator.
    private var isKeyboardUp: Bool { keyboardTop < view.bounds.height - view.safeAreaInsets.bottom - 40 }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        // The field gets its height in the same pass, and in the same animation.
        if !isFitting, fit() {
            isFitting = true
            view.setNeedsLayout()
            view.layoutIfNeeded()
            isFitting = false
        }
        place()
    }

    override func viewWillTransition(to size: CGSize, with coordinator: any UIViewControllerTransitionCoordinator) {
        super.viewWillTransition(to: size, with: coordinator)
        isTurning = true
        coordinator.animate(alongsideTransition: nil) { [weak self] _ in
            self?.isTurning = false
            self?.view.setNeedsLayout()
        }
    }

    override func viewSafeAreaInsetsDidChange() {
        super.viewSafeAreaInsetsDidChange()
        // On a turn it comes after the keyboard's place.
        view.setNeedsLayout()
    }

    /// Until button and field are right: with another button, or on a phone that was turned, the field has another
    /// width, and it lies deeper than what is laid out by now. True: something had to be changed.
    private func fit() -> Bool {
        for number in 0..<4 {
            composer.layoutIfNeeded()
            if !fitField() { return number > 0 }
        }
        return true
    }

    /// The field gets the height that is right. True: it had another one.
    private func fitField() -> Bool {
        let isHidden = !isKeyboardUp
        if hideButton.isHidden != isHidden {
            hideButton.isHidden = isHidden
            return true
        }
        guard field.bounds.width > 0 else { return false }
        let least = max(44, field.leastHeight) + composer.bounds.height - row.bounds.height
        let fits = keyboardTop - view.safeAreaInsets.top - top >= least
        if fits != isTopShown {
            isTopShown = fits
            topFits?(fits)
        }
        let room = keyboardTop - upperEnd
        let height = max(44, field.height(width: field.bounds.width, room: room))
        guard height != fieldHeight.constant else { return false }
        fieldHeight.constant = height
        return true
    }

    /// What else lies over the list's ends. This page alone tells the list what is covered: it adds the composer and
    /// the keyboard. The same numbers again move nothing.
    func cover(top: CGFloat, bottom: CGFloat) {
        guard top != self.top || bottom != self.bottom else { return }
        (self.top, self.bottom) = (top, bottom)
        viewIfLoaded?.setNeedsLayout()
    }

    /// Less is left for the list than one row.
    private var hasNoRoom: Bool {
        composer.frame.minY - bottom - upperEnd
            < UIFontMetrics(forTextStyle: .body).scaledValue(
                for: LayoutRules.row, compatibleWith: traitCollection)
    }

    private func place() {
        // A list that goes is seen until all has arrived.
        if !hasNoRoom { timeline.isCovered = false }
        coverList()
        // Else the finger would have to reach the keyboard itself.
        let padding = composer.bounds.height
        if view.keyboardLayoutGuide.keyboardDismissPadding != padding {
            view.keyboardLayoutGuide.keyboardDismissPadding = padding
        }
    }

    /// What composer and keyboard cover of the list, beside the safe area.
    private var covered: CGFloat {
        max(0, view.bounds.height - view.safeAreaInsets.bottom - composer.frame.minY) + bottom
    }

    private var isAnimated: Bool { UIView.areAnimationsEnabled && UIView.inheritedAnimationDuration > 0 }

    private func coverList() {
        let covered = covered
        // The system turns the lines by themselves; with the composer's way on top they would be further off.
        guard isAnimated || isUnderWay, !isTurning else { return settle() }
        let old = list?.contentInset.bottom ?? 0
        if timeline.followsNewest {
            // Gone to the end on the way, it stands with what is covered in the end: not all of it is, on screen.
            let least = max(0, min(covered, old, covered - max(0, behind)))
            timeline.cover(top: isTopShown ? top : 0, bottom: least)
            goAlong(covered - least)
        } else if lift == 0 || covered < old {
            // The lines stay, but for those that would stand past the list's end.
            let way = timeline.cover(top: isTopShown ? top : 0, bottom: covered)
            if way != 0, lift == 0, timeline.followsNewest {
                goAlong(0)
                // It has less far to go than the composer: until both arrive the composer covers its end.
                let left = old - covered - way
                if isAnimated, !ride(slack, from: left), behind != 0 {
                    share = 1 + left / behind
                    UIView.performWithoutAnimation { putHolder() }
                }
            } else {
                if way != 0 { UIView.performWithoutAnimation { lift(lift + way) } }
                lift(0)
            }
        }
        if #available(iOS 26.0, *) {
            upperCover.isHidden = lift == 0 && share == nil && holder.layer.animationKeys() == nil
        }
        watch()
    }

    /// So much lower than its place the composer still is on screen.
    private var behind: CGFloat { edge.layer.presentation().map { $0.position.y - edge.layer.position.y } ?? 0 }

    /// The list goes where its reading wants it, also while the keyboard moves.
    private func listHasGone() {
        guard isUnderWay else { return }
        if !timeline.followsNewest {
            // It stands where the line is seen when all has arrived.
            UIView.performWithoutAnimation {
                lift(0)
                holder.layer.removeAllAnimations()
                timeline.cover(top: isTopShown ? top : 0, bottom: covered)
            }
        }
        coverList()
    }

    /// The list takes over every movement of the composer that still runs, whenever it began: so the newest line stands
    /// right above it in every frame, also when the keyboard turns back or the field grows on the way.
    private func goAlong(_ new: CGFloat) {
        UIView.performWithoutAnimation { lift(new) }
        let running = edge.layer.animationKeys() ?? []
        for key in holder.layer.animationKeys() ?? [] where key != slack && !running.contains(key) {
            holder.layer.removeAnimation(forKey: key)
        }
        let known = share
        share = nil
        for key in running where !rides(key) && !ride(key, as: key) {
            holder.layer.removeAllAnimations()
            share = known ?? 1
            return putHolder()
        }
    }

    /// The list goes by this animation already. The copy that began together with it is not made anew: a later one can
    /// be some milliseconds ahead of an original whose first frame came late, though both name the same beginning.
    private func rides(_ key: String) -> Bool {
        guard let begin = edge.layer.animation(forKey: key)?.beginTime, begin != 0 else { return false }
        return holder.layer.animation(forKey: key)?.beginTime == begin
    }

    /// The list goes on screen as the composer does by the animation `running`, or by its newest one; `from`: from
    /// another distance. False: it is none that can be copied.
    private func ride(_ name: String, as running: String? = nil, from: CGFloat? = nil) -> Bool {
        guard !copiesNothing, let key = running ?? edge.layer.animationKeys()?.last,
            let running = edge.layer.animation(forKey: key) as? CABasicAnimation, running.keyPath == "position",
            running.isAdditive, let place = running.fromValue as? CGPoint, let own = running.copy() as? CABasicAnimation
        else { return false }
        own.keyPath = "sublayerTransform.translation.y"
        own.fromValue = from ?? place.y
        own.toValue = 0
        own.delegate = nil
        holder.layer.add(own, forKey: name)
        return true
    }

    private func lift(_ new: CGFloat) {
        guard new != lift else { return }
        lift = new
        putHolder()
    }

    private func putHolder() {
        holder.layer.sublayerTransform = CATransform3DMakeTranslation(0, (share ?? 0) * behind - lift, 0)
    }

    /// All has arrived: the list takes its new place, and nothing on screen moves.
    private func settle() {
        link?.invalidate()
        link = nil
        UIView.performWithoutAnimation {
            let was = lift
            share = nil
            lift = 0
            putHolder()
            holder.layer.removeAllAnimations()
            upperCover.isHidden = true
            timeline.cover(top: isTopShown ? top : 0, bottom: covered, lift: was)
            timeline.isCovered = hasNoRoom
        }
    }

    private func watch() {
        guard link == nil else { return }
        let link = CADisplayLink(target: self, selector: #selector(frameCame))
        link.add(to: .main, forMode: .common)
        self.link = link
    }

    @objc private func frameCame() {
        if view.window == nil || !isUnderWay { return settle() }
        if share != nil { UIView.performWithoutAnimation { putHolder() } }
    }

    /// Composer or list are not yet on screen where they were put.
    var isUnderWay: Bool {
        func isAway(_ layer: CALayer, _ place: (CALayer) -> CGFloat) -> Bool {
            layer.presentation().map { abs(place($0) - place(layer)) > 0.05 } ?? false
        }
        return isAway(edge.layer) { $0.position.y } || isAway(holder.layer) { $0.sublayerTransform.m42 }
    }
}

extension WritingController: CustomReflectable {
    /// `dump` would print what was typed.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
