import RustketCore
import RustketKit
import UIKit

/// The page on which one writes: the composer, and over it the list of the room's messages while there is one. It is the
/// one owner of the keyboard. The list keeps the whole height; what the composer and the keyboard cover is its lower
/// inset.
final class WritingController: UIViewController {
    /// Comes and goes by `show`.
    private(set) var timeline: TimelineController?
    /// Its lower end is the keyboard's upper one.
    let composer = ComposerView()
    var field: MessageField { composer.field }
    let update = AfterUpdate()
    var sendButton: UIButton { composer.sendButton }
    var hideButton: UIButton { composer.hideButton }

    /// What lies over the upper end of the list, below the bars.
    private(set) var top: CGFloat = 0
    /// Of a room: its owner leaves the list a row in any case, and what it knows can be a turn old.
    var isTopOptional = false
    /// What lies over its lower end, above the composer.
    private var bottom: CGFloat = 0

    /// Told how the page stands when that has changed: after the layout, in a turn of its own, for SwiftUI must not hear
    /// of it in the middle of an update.
    var stands: ((ComposerPlace) -> Void)?
    private var told: ComposerPlace?
    private var isTelling = false
    /// What lies over the list has to give way where field and button have no room beside it.
    var isTopShown: Bool { composer.topFits }

    /// The button under the question was tapped, in time.
    var agreed: (UnencryptedReason) -> Void = { _ in }
    /// Of the question in the field's place.
    private(set) lazy var gate = QuestionGate { [weak self] in self?.isInSight ?? false }
    private var hasAppeared = false
    /// The page was on screen before, and what lay over it has gone.
    var comesBack: () -> Void = {}
    private var wasThere = false

    /// The button to the newest message was tapped.
    var toNewest: () -> Void = {}
    private let newest = HostedView()
    private lazy var newestPlace = (
        end: newest.bottomAnchor.constraint(equalTo: composer.topAnchor),
        width: newest.widthAnchor.constraint(equalToConstant: 0),
        height: newest.heightAnchor.constraint(equalToConstant: 0)
    )
    /// Above and below the button.
    private static let gap: CGFloat = 4

    /// Gets one line for the app's log, once, when the list follows the composer by the frame.
    var log: ((String) -> Void)?

    /// What the composer stands on. A test gives another one before there is a view.
    var makeGuide: (UIView) -> UILayoutGuide = { $0.keyboardLayoutGuide }
    private lazy var guide = makeGuide(view)
    /// So far from the guide the composer stands: only while that is wrong it is not 0, see `heedKeyboard`.
    private lazy var stand = composer.bottomAnchor.constraint(equalTo: guide.topAnchor)
    /// In place of `stand` while `isApart`.
    private lazy var lowest = composer.bottomAnchor.constraint(equalTo: view.safeAreaLayoutGuide.bottomAnchor)
    /// The page slides in, or did just now, and the keyboard that is up is not its own field's: it goes away with the
    /// page before. The guide of this page names that one's place all the same, and until after the slide.
    private(set) var isApart = false
    private var isSliding = false
    /// After a turn, see `heedKeyboard`. Not from iOS 27 on; a test with a guide of its own can say otherwise.
    var canGuideBeWrong: Bool = {
        if #available(iOS 27.0, *) { false } else { true }
    }()
    /// As it stood at the end of a turn, until it changes.
    private var guideAfterTurn: CGRect?
    /// Where the keyboard itself says that it is or goes to, on the screen.
    private var toldKeyboard: CGRect?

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
    private var isFitting = false
    /// The list came just now, and where it stands is not known yet.
    private var hasComeNow = false
    /// So much of the list was covered when the menu of a message opened, or by ear the page of its text. The system
    /// takes the keyboard away for them and brings it back: a list that does not follow its end keeps its place
    /// meanwhile, else it would be moved to its end, and stay there.
    private var kept: CGFloat?
    private var keeping: Task<Void, Never>?

    init(_ timeline: TimelineController? = nil) {
        self.timeline = timeline
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    private var list: UIScrollView? { timeline?.view as? UIScrollView }

    override func loadView() {
        // Read in this order: on screen the others lie over the list.
        view = SpokenView { [weak self] in
            guard let self else { return [] }
            return [timeline?.viewIfLoaded, newest, composer].compactMap { $0 }.filter { !$0.isHidden }
        }
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        ground.backgroundColor = .systemBackground
        for part in [holder, upperCover, newest, ground, composer, edge] {
            view.addSubview(part)
            part.translatesAutoresizingMaskIntoConstraints = false
        }
        upperCover.isHidden = true
        upperCover.isUserInteractionEnabled = false
        if #unavailable(iOS 27) {
            // As light, or as dark, as the hard edge that it stands in for (`passesUnderBar`): else the bar would blink.
            upperCover.contentView.backgroundColor = .systemBackground.withAlphaComponent(0.9)
        }
        newest.isHidden = true
        if let timeline { putIn(timeline) }
        field.changed = { [weak self] in self?.fieldChanged() }
        composer.answerTouched = { [weak self] in self?.gate.touched() }
        composer.answered = { [weak self] why in
            guard let self, gate.accepts() else { return }
            agreed(why)
        }
        gate.rests = { [weak self] in self?.composer.isSendResting = $0 }
        // In SwiftUI, after a turn, only the composer is laid out with its last width.
        field.widthChanged = { [weak self] in self?.view.setNeedsLayout() }
        NSLayoutConstraint.activate([
            holder.topAnchor.constraint(equalTo: view.topAnchor),
            holder.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            holder.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            holder.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            upperCover.topAnchor.constraint(equalTo: view.topAnchor),
            upperCover.bottomAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            upperCover.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            upperCover.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            newest.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor, constant: -12),
            newestPlace.end, newestPlace.width, newestPlace.height,
            ground.topAnchor.constraint(equalTo: composer.topAnchor),
            ground.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            ground.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            ground.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            edge.topAnchor.constraint(equalTo: composer.topAnchor),
            edge.heightAnchor.constraint(equalToConstant: 0),
            edge.widthAnchor.constraint(equalToConstant: 0),
            edge.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            stand,
            composer.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor),
            composer.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor),
            composer.hairline.topAnchor.constraint(equalTo: composer.topAnchor),
            composer.hairline.heightAnchor.constraint(equalToConstant: 1 / max(1, traitCollection.displayScale)),
            composer.hairline.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            composer.hairline.trailingAnchor.constraint(equalTo: view.trailingAnchor),
        ])
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self, UITraitLegibilityWeight.self]) {
            (self: Self, _) in
            self.view.setNeedsLayout()
        }
        for name in [UIResponder.keyboardWillChangeFrameNotification, UIResponder.keyboardDidChangeFrameNotification] {
            NotificationCenter.default.addObserver(self, selector: #selector(keyboardTells), name: name, object: nil)
        }
        NotificationCenter.default.addObserver(
            self, selector: #selector(fieldBegins), name: MessageField.getsFocus, object: field)
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        standApart(isSlidingIn && !field.isFirstResponder)
        guard isApart, let slide = transitionCoordinator else { return }
        isSliding = true
        slide.animate(alongsideTransition: nil) { [weak self] _ in
            self?.isSliding = false
            self?.view.setNeedsLayout()
        }
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        hasAppeared = true
        gate.look()
        if wasThere { comesBack() }
        wasThere = true
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        hasAppeared = false
        gate.look()
    }

    /// The question can be read, with nothing over it.
    private var isInSight: Bool { composer.lineFits && isBeforeEyes }

    /// The page stands still with nothing over it.
    private var isBeforeEyes: Bool {
        guard hasAppeared, !isTurning, transitionCoordinator == nil, let window = view.window else { return false }
        return window.isKeyWindow && window.windowScene?.activationState == .foregroundActive && !isPresentedOver
    }

    /// Not the page that a finger had half-way out and lets back.
    private var isSlidingIn: Bool {
        guard let slide = transitionCoordinator, slide.presentationStyle == .none,
            let new = slide.viewController(forKey: .to)
        else { return false }
        return sequence(first: self, next: \UIViewController.parent).contains { $0 === new }
    }

    // The keyboard

    private var opening: Task<Void, Never>?
    /// The field is to have the keyboard as soon as it can.
    var isFieldAwaited: Bool { opening != nil }

    /// Asked of the owner: nothing lies over the page, nor is on its way there.
    var isFree: () -> Bool = { true }

    /// The field has the keyboard that was waited for.
    var fieldCame: () -> Void = {}

    /// The person has chosen what they write in the field: it gets the keyboard, and VoiceOver goes there. Not while a
    /// menu or a sheet, in which they chose it, is on screen still: the system would take the keyboard away again.
    func awaitField() {
        opening?.cancel()
        opening = Task { [weak self] in
            var isSaid = false
            // What lies over the page may stay there for long: it is asked for less and less often.
            var pause = 50
            while let self, !Task.isCancelled {
                if canOpenField {
                    field.openKeyboard()
                    if field.isFirstResponder, !isSaid {
                        isSaid = true
                        Say.changed(field)
                        fieldCame()
                    }
                    if isSaid, timeline?.witness.hasMenu != true { break }
                }
                do { try await Task.sleep(for: .milliseconds(pause)) } catch { return }
                pause = min(pause + 10, 500)
            }
            if !Task.isCancelled { self?.opening = nil }
        }
    }

    /// It was there before something lay over the page. VoiceOver goes elsewhere.
    func bringKeyboardBack() {
        if canOpenField, !field.isFirstResponder { field.openKeyboard() }
    }

    func leaveField() {
        opening?.cancel()
        opening = nil
    }

    private var canOpenField: Bool { field.isEditable && !field.isHidden && isBeforeEyes && isFree() }

    // The list

    /// Takes a list, or gives its own up for good. Composer, field, text, cursor and keyboard know nothing of it, also
    /// while they move.
    func show(_ new: TimelineController?) {
        guard new !== timeline else { return }
        guard isViewLoaded else {
            timeline = new
            return
        }
        UIView.performWithoutAnimation {
            if let timeline { takeAway(timeline) }
            timeline = new
            if let new { putIn(new) }
            view.setNeedsLayout()
            guard view.window != nil else { return }
            view.layoutIfNeeded()
        }
    }

    private func putIn(_ timeline: TimelineController) {
        guard let list = timeline.view else { return }
        addChild(timeline)
        holder.addSubview(list)
        list.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            list.topAnchor.constraint(equalTo: holder.topAnchor),
            list.bottomAnchor.constraint(equalTo: holder.bottomAnchor),
            list.leadingAnchor.constraint(equalTo: holder.leadingAnchor),
            list.trailingAnchor.constraint(equalTo: holder.trailingAnchor),
        ])
        timeline.didMove(toParent: self)
        hasComeNow = true
        timeline.isUnderWay = { [weak self] in self?.isUnderWay ?? false }
        timeline.hasGone = { [weak self] in self?.listHasGone() }
        timeline.menuComes = { [weak self] in self?.keepCovered() }
        self.list?.keyboardDismissMode = .interactive
        setContentScrollView(self.list)
    }

    private func takeAway(_ timeline: TimelineController) {
        timeline.goes()
        timeline.willMove(toParent: nil)
        timeline.view.removeFromSuperview()
        timeline.removeFromParent()
        timeline.isUnderWay = { false }
        timeline.hasGone = {}
        timeline.menuComes = {}
        letGo()
        setContentScrollView(nil)
        // The composer's way goes on, for the next one too; what this list had of its own does not.
        if share != nil { share = 1 }
        lift = 0
        putHolder()
        holder.layer.removeAnimation(forKey: slack)
        coverUpper(isMoving: false)
    }

    // The composer

    /// What stands in it. The newest message moves with a line that comes or goes, in the same frame. The same again
    /// changes nothing.
    func show(_ value: ComposerValue) {
        let old = composer.value
        guard value != old else { return }
        loadViewIfNeeded()
        // Before "Send" comes to the question's place.
        if value.question == nil { gate.asks(false) }
        composer.show(value)
        if value.newest != old.newest, let new = value.newest {
            newest.show(
                NewestLook(label: new.label, count: new.count) { [weak self] in self?.toNewest() })
        }
        layOut()
        if value.question != nil { gate.asks(true) }
    }

    private func fieldChanged() {
        composer.textChanged()
        layOut()
    }

    /// Composer and list get their new places in the same frame.
    private func layOut() {
        guard viewIfLoaded?.window != nil else { return }
        UIView.performWithoutAnimation {
            // Before the text is laid out: a long one costs much, and would be laid out twice.
            _ = fit()
            view.setNeedsLayout()
            view.layoutIfNeeded()
        }
    }

    // The places

    /// Below the bars and what lies over the list.
    var upperEnd: CGFloat { view.safeAreaInsets.top + (isTopShown ? top : 0) }

    var keyboardTop: CGFloat {
        isApart ? view.bounds.height - view.safeAreaInsets.bottom : guide.layoutFrame.minY + stand.constant
    }

    /// While the phone is turned the guide can still have the other height of the home indicator.
    private var isKeyboardUp: Bool { isUp(keyboardTop) }
    private func isUp(_ top: CGFloat) -> Bool { top < view.bounds.height - view.safeAreaInsets.bottom - 40 }

    override func viewWillLayoutSubviews() {
        super.viewWillLayoutSubviews()
        update.now()
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        // The field gets its height in the same pass, and in the same animation.
        if !isFitting, fit() {
            isFitting = true
            view.setNeedsLayout()
            view.layoutIfNeeded()
            isFitting = false
        }
        putList()
        tell()
    }

    override func viewWillTransition(to size: CGSize, with coordinator: any UIViewControllerTransitionCoordinator) {
        super.viewWillTransition(to: size, with: coordinator)
        isTurning = true
        letGo()
        coordinator.animate(alongsideTransition: nil) { [weak self] _ in
            guard let self else { return }
            isTurning = false
            guideAfterTurn = canGuideBeWrong ? guide.layoutFrame : nil
            view.setNeedsLayout()
        }
    }

    override func viewSafeAreaInsetsDidChange() {
        super.viewSafeAreaInsetsDidChange()
        // On a turn it comes after the keyboard's place.
        view.setNeedsLayout()
    }

    @objc private func keyboardTells(_ note: Notification) {
        // That of another app, as where its banner is answered, says nothing of this one's.
        guard note.userInfo?[UIResponder.keyboardIsLocalUserInfoKey] as? Bool != false else { return }
        toldKeyboard = note.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect
        if guideAfterTurn != nil || isApart { view.setNeedsLayout() }
    }

    /// UIKit gives a page that comes back the focus that it had: from then on the keyboard is its own.
    @objc private func fieldBegins() {
        guard isApart else { return }
        standApart(false)
        view.setNeedsLayout()
    }

    private func standApart(_ new: Bool) {
        guard new != isApart else { return }
        isApart = new
        (new ? stand : lowest).isActive = false
        (new ? lowest : stand).isActive = true
    }

    /// The keyboard of the page before has gone: the guide says again what this page needs. Nothing moves.
    private func endApart() {
        if isApart, !isSliding, !isUp(guide.layoutFrame.minY) { standApart(false) }
    }

    /// iOS 26.5 (23F77), not 27.3, leaves the guide wrong when the phone is turned with the keyboard open, under a bare text
    /// view too, until the keyboard closes: in landscape 4 points too low; in a window beside the app's own, as a test
    /// has it, with its sides exchanged: (0 -472 204x874) on a page of 874x402. For so long what the keyboard has told
    /// of itself counts. True: the composer has to move.
    private func heedKeyboard() -> Bool {
        var off: CGFloat = 0
        if !isTurning, let place = guideAfterTurn {
            if guide.layoutFrame != place {
                guideAfterTurn = nil
            } else if isUp(place.minY), let toldKeyboard, let screen = view.window?.screen {
                let (told, page) = (view.convert(toldKeyboard, from: screen.coordinateSpace), view.bounds)
                // Else it is of the phone before the turn.
                if abs(told.minX) < 1, abs(told.width - page.width) < 1 {
                    off = max(0, min(told.minY, page.height - view.safeAreaInsets.bottom)) - place.minY
                }
            }
        }
        if abs(off) < 1 { off = 0 }
        guard stand.constant != off else { return false }
        stand.constant = off
        return true
    }

    /// The parts of the composer, and the button over it, get the heights that are right. True: one had another.
    private func fit() -> Bool {
        endApart()
        let moves = heedKeyboard()
        composer.isKeyboardUp = isKeyboardUp
        let isOther = composer.fit(
            ComposerView.Room(
                height: keyboardTop - view.safeAreaInsets.top, top: top,
                list: leastList + (isTopOptional ? bottom : 0), isTopOptional: isTopOptional,
                page: view.bounds.height))
        return fitNewest() || isOther || moves
    }

    private func fitNewest() -> Bool {
        guard timeline != nil, composer.value.newest != nil else {
            newest.isHidden = true
            return false
        }
        let size = newest.size()
        // Neither over what stands above the messages nor over a short message.
        let left = keyboardTop - composer.fitted - bottom - upperEnd
        newest.isHidden = left < max(leastList, size.height + 2 * Self.gap)
        let new = (-bottom - Self.gap, size.width.rounded(.up), size.height.rounded(.up))
        guard (newestPlace.end.constant, newestPlace.width.constant, newestPlace.height.constant) != new else {
            return false
        }
        (newestPlace.end.constant, newestPlace.width.constant, newestPlace.height.constant) = new
        return true
    }

    private func tell() {
        guard stands != nil, !isTelling, view.window != nil, place != told else { return }
        isTelling = true
        Task { [weak self] in
            guard let self else { return }
            isTelling = false
            let place = place
            guard place != told else { return }
            told = place
            stands?(place)
        }
    }

    var place: ComposerPlace {
        ComposerPlace(
            height: composer.fitted, topFits: isTopShown, least: composer.least, lineFits: composer.lineFits)
    }

    /// What else lies over the list's ends. This page alone tells the list what is covered: it adds the composer and
    /// the keyboard. The same numbers again move nothing.
    func cover(top: CGFloat, bottom: CGFloat) {
        guard top != self.top || bottom != self.bottom else { return }
        (self.top, self.bottom) = (top, bottom)
        viewIfLoaded?.setNeedsLayout()
    }

    /// One row.
    private var leastList: CGFloat {
        UIFontMetrics(forTextStyle: .body).scaledValue(for: LayoutRules.row, compatibleWith: traitCollection)
    }

    /// The composer has counted a short message only where the top is optional; else the places on screen are asked, which
    /// are whole pixels.
    private var hasNoRoom: Bool {
        isTopOptional ? !composer.leavesList : composer.frame.minY - bottom - upperEnd < leastList - 0.5
    }

    private func putList() {
        // A list that goes is seen until all has arrived.
        if !hasNoRoom { timeline?.isCovered = false }
        coverList()
        // Else the finger would have to reach the keyboard itself.
        let padding = composer.bounds.height
        if view.keyboardLayoutGuide.keyboardDismissPadding != padding {
            view.keyboardLayoutGuide.keyboardDismissPadding = padding
        }
    }

    /// What composer and keyboard cover of the list, beside the safe area.
    private var covered: CGFloat { max(coveredNow, kept ?? 0) }

    private var coveredNow: CGFloat {
        max(0, view.bounds.height - view.safeAreaInsets.bottom - composer.frame.minY) + bottom
    }

    // The menu of a message

    /// Until neither the menu nor the page of a choice lies over the list: of the end of either nobody tells for certain.
    /// That the keyboard is back ends nothing, for the page that comes next takes it away again. A list that goes to
    /// its end meanwhile goes with the composer again, else its lines would drop when the keyboard is back.
    func keepCovered() {
        guard let timeline, !timeline.followsNewest else { return letGo() }
        kept = covered
        keeping?.cancel()
        keeping = Task { [weak self] in
            while self?.isKeeping == true {
                do { try await Task.sleep(for: .milliseconds(100)) } catch { return }
            }
            self?.letGo()
            self?.view.setNeedsLayout()
        }
    }

    private var isKeeping: Bool {
        timeline?.followsNewest == false && (timeline?.witness.hasMenu == true || isPresentedOver || !isFree())
    }

    private func letGo() {
        keeping?.cancel()
        (kept, keeping) = (nil, nil)
    }

    private var isAnimated: Bool { UIView.areAnimationsEnabled && UIView.inheritedAnimationDuration > 0 }

    private func coverList() {
        // The system turns the lines by themselves; with the composer's way on top they would be further off.
        guard isAnimated || isUnderWay, !isTurning else { return settle() }
        guard let timeline else {
            // A list that comes on the way finds the copies that began together with it: later ones would be ahead.
            goAlong(0)
            return watch()
        }
        let covered = covered
        if hasComeNow, timeline.isPlaced {
            hasComeNow = false
            // It stands somewhere else, and there it stays.
            if !timeline.followsNewest { goAlone() }
        }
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
                    tellFallback()
                    UIView.performWithoutAnimation { putHolder() }
                }
            } else {
                if way != 0 { UIView.performWithoutAnimation { lift(lift + way) } }
                lift(0)
            }
        }
        coverUpper(isMoving: lift != 0 || share != nil || holder.layer.animationKeys() != nil)
        watch()
    }

    /// iOS 26 draws its edge a little lower than the bar, but not where a strip stands below the bar: words could be
    /// read between the two.
    private func coverUpper(isMoving: Bool) {
        if #available(iOS 27, *) {
            upperCover.isHidden = !isMoving
        } else if #available(iOS 26, *) {
            upperCover.isHidden = !isMoving && upperEnd == view.safeAreaInsets.top
        }
    }

    /// So much lower than its place the composer still is on screen.
    private var behind: CGFloat { edge.layer.presentation().map { $0.position.y - edge.layer.position.y } ?? 0 }

    /// The list goes where its reading wants it, also while the keyboard moves.
    private func listHasGone() {
        guard isUnderWay, let timeline else { return }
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
            tellFallback()
            return UIView.performWithoutAnimation { putHolder() }
        }
    }

    /// The list goes no longer as the composer does.
    private func goAlone() {
        share = nil
        holder.layer.removeAllAnimations()
        UIView.performWithoutAnimation { putHolder() }
    }

    /// The next system may move its keyboard in another way: the log is where that is seen first.
    private func tellFallback() {
        log?("The keyboard moves in an unknown way: the list follows by the frame")
        log = nil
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
        let wasAway = holder.layer.sublayerTransform.m42 != 0
        holder.layer.sublayerTransform = CATransform3DMakeTranslation(0, (share ?? 0) * behind - lift, 0)
        guard wasAway, holder.layer.sublayerTransform.m42 == 0 else { return }
        // SwiftUI keeps the places of a row's elements until UIKit says that a view over the row has moved. Of a layer
        // it says nothing, and VoiceOver would find the rows where they stood meanwhile. On screen this moves nothing.
        UIView.performWithoutAnimation {
            holder.transform3D = CATransform3DMakeTranslation(0, 0, 1)
            holder.transform3D = CATransform3DIdentity
        }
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
            coverUpper(isMoving: false)
            // No more than there is: the end of a list of which nothing is free would stand above its upper end.
            let most = max(0, view.bounds.height - view.safeAreaInsets.bottom - upperEnd)
            timeline?.cover(top: isTopShown ? top : 0, bottom: min(covered, most), lift: was)
            timeline?.isCovered = hasNoRoom
            hasComeNow = false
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

/// Tells by ear what stands on it in an order of its own. Not on iOS 17: nobody asks there what is under a finger, and
/// by an order the system would find a message that lies under "Send".
final class SpokenView: UIView {
    /// A test can see here how it is there.
    var isOrdered: Bool = {
        if #available(iOS 18.0, *) { true } else { false }
    }()
    private let parts: () -> [UIView]

    init(_ parts: @escaping () -> [UIView]) {
        self.parts = parts
        super.init(frame: .zero)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    override var accessibilityElements: [Any]? {
        get { isOrdered ? parts() : nil }
        set {}
    }

    /// A finger that explores the screen meets what is seen there. By the order alone it would be a message that lies
    /// under the button or the composer.
    @available(iOS 18.0, *)
    override func accessibilityHitTest(_ point: CGPoint, event: UIEvent?) -> Any? {
        let over = !isOrdered ? nil : parts().last { $0.bounds.contains(convert(point, to: $0)) }
        guard let over else { return super.accessibilityHitTest(point, event: event) }
        return over.accessibilityHitTest(convert(point, to: over), event: event)
    }
}
