import RustketCore
import RustketKit
import SwiftUI
import UIKit

/// The picture viewer over a room: black and dark whatever the phone has, over everything, with the room under it while
/// a finger draws it down. What is shown, loaded and said is `ViewerModel`'s; this page draws that and has the fingers.
final class ViewerPage: SheetPage, UIGestureRecognizerDelegate {
    /// Between two pictures.
    private static let gap: CGFloat = 20
    /// So long a picture that loads says nothing.
    static let quiet = Duration.milliseconds(500)
    /// Of the page: the upper bar, and what is said, are no higher.
    private static let mostTop: CGFloat = 0.4
    /// So much stays of the upper bar where what is said has no room.
    private static let leastTop: CGFloat = 0.22

    private let viewer: ViewerModel
    private weak var model: RoomModel?
    private let texts: Texts
    private let context: RowContext?
    private let pictures: LargePictures<UIImage>
    private let isWanted: () -> Bool

    private let ground = UIView()
    private let stage = UIView()
    private let ear = PictureEar()
    private let (top, bottom, said) = (ViewerBar(), ViewerBar(), ViewerBar(cornerRadius: 12))
    private var looks: (top: ViewerTopLook?, bottom: ViewerBottomLook?, said: ViewerSaidLook?)
    /// Not all of it has room.
    private var isShort = (top: false, said: false)

    private(set) var pane: PicturePane
    /// The neighbours that a finger or a slide has brought in.
    private var sides: [Turn: PicturePane] = [:]
    /// So far the shown picture is from its place.
    private var x: CGFloat = 0
    private var start: CGFloat = 0
    private var slides = 0
    private var way = SwipeRules.Kind.sideways
    private let pan = UIPanGestureRecognizer()

    private(set) var areBarsShown = true
    /// It slides away by itself.
    private var isLeaving = false

    /// The picture and the page before it can both be on their way.
    private enum Load { case picture, older }

    @MainActor
    private struct Wait {
        let since = RestClock.now()
        let place: FilePlace
        /// Draws once it has lasted.
        let draws: Task<Void, Never>
    }

    private var waits: [Load: Wait] = [:]
    /// When the buttons came: a tap that was meant for something else is none on them.
    private var retryCame: ContinuousClock.Instant?
    private var olderCame: ContinuousClock.Instant?

    private(set) var player: MovingPlayer?
    /// The person's answer for the shown picture. Nil: they have not said.
    private var plays: Bool?

    private var share: ViewerShare?

    /// What VoiceOver was told last.
    private var told: (place: FilePlace, said: LocalizedText?)?

    /// The bars stay for whoever finds them by another way than a finger. A test can say so.
    var needsBars: () -> Bool = { UIAccessibility.isVoiceOverRunning || UIAccessibility.isSwitchControlRunning }
    var reducesMotion: () -> Bool = { UIAccessibility.isReduceMotionEnabled }

    init(
        _ viewer: ViewerModel, of model: RoomModel, _ drawing: TimelineDrawing, isWanted: @escaping () -> Bool,
        closed: @escaping () -> Void
    ) {
        (self.viewer, self.model, texts, self.isWanted) = (viewer, model, drawing.texts, isWanted)
        context = model.header.map {
            RowContext($0, formats: drawing.formats.rows, texts: drawing.texts, me: nil, now: RowClock.now)
        }
        pictures = LargePictures(
            of: viewer, rows: drawing.pictures?.loader, server: drawing.pictures?.server ?? "", decode: Pictures.large)
        pane = PicturePane(viewer.picture)
        super.init(isWanted: isWanted, closed: closed)
        modalPresentationStyle = .overFullScreen
        modalTransitionStyle = .crossDissolve
        modalPresentationCapturesStatusBarAppearance = true
        overrideUserInterfaceStyle = .dark
    }

    override var preferredStatusBarStyle: UIStatusBarStyle { .lightContent }
    override var prefersStatusBarHidden: Bool { !areBarsShown }
    override var preferredStatusBarUpdateAnimation: UIStatusBarAnimation { .fade }

    // The page

    override func viewDidLoad() {
        super.viewDidLoad()
        view.accessibilityIdentifier = "viewer.page"
        view.accessibilityViewIsModal = true
        ground.backgroundColor = .black
        for part in [ground, stage, top, said, bottom] { view.addSubview(part) }
        stage.addSubview(ear)
        add(pane)
        // The picture comes first.
        view.accessibilityElements = [ear, top, said, bottom]
        ear.step = { [weak self] in self?.step($0) }
        ear.activated = { [weak self] in self?.playOrPause() ?? false }

        pan.addTarget(self, action: #selector(panned))
        pan.maximumNumberOfTouches = 1
        pan.delegate = self
        view.addGestureRecognizer(pan)
        let double = UITapGestureRecognizer(target: self, action: #selector(tappedTwice))
        double.numberOfTapsRequired = 2
        let single = UITapGestureRecognizer(target: self, action: #selector(tapped))
        single.require(toFail: double)
        for tap in [double, single] { stage.addGestureRecognizer(tap) }

        for name in [
            UIAccessibility.voiceOverStatusDidChangeNotification,
            UIAccessibility.switchControlStatusDidChangeNotification,
        ] {
            NotificationCenter.default.addObserver(self, selector: #selector(earChanged), name: name, object: nil)
        }
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self, UITraitLegibilityWeight.self]) {
            (self: Self, _) in
            self.view.setNeedsLayout()
        }
        follow()
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        guard ground.frame != view.bounds || insets != laidInsets else { return placeBars() }
        laidInsets = insets
        ground.frame = view.bounds
        stage.frame = view.bounds
        placePanes()
        drawBars()
        placeBars()
    }

    private var laidInsets = UIEdgeInsets.zero
    private var insets: UIEdgeInsets { view.safeAreaInsets }

    override func viewSafeAreaInsetsDidChange() {
        super.viewSafeAreaInsetsDidChange()
        view.setNeedsLayout()
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        if presentingViewController == nil || isBeingDismissed { ends() }
    }

    override func goes() {
        // It is told so while it goes by itself, too.
        if !isLeaving { super.goes() }
    }

    /// Nothing of it works on.
    private func ends() {
        player?.stop()
        player = nil
        for wait in waits.values { wait.draws.cancel() }
        waits = [:]
        share?.end()
        share = nil
    }

    // What the model says

    /// Draws now, and again with every change of what was read for it.
    private func follow() {
        withObservationTracking {
            draw()
        } onChange: { [weak self] in
            Task { @MainActor in self?.follow() }
        }
    }

    private func draw() {
        // One that was closed keeps its last picture while it goes.
        guard isWanted() else { return ends() }
        let place = viewer.place
        if place.picture.place != pane.picture.place {
            // It was not a step of this page: one to an older picture has waited for its page of the history.
            slide(to: place.picture, .older)
        } else {
            pane.show(still(place.picture), of: place.picture)
        }
        for (way, side) in sides {
            if let next = viewer.neighbour(way), next.place == side.picture.place { side.show(still(next), of: next) }
        }
        shareFile()
        drawPlayer()
        drawBars()
        placeBars()
        tell(place)
    }

    /// As it stands without a player.
    private func still(_ picture: ViewerPicture) -> UIImage? {
        let still = pictures.large(picture) ?? pictures.small(picture)
        // The last frame stays while it stands still.
        if let player, player.framesShown > 0, picture.place == pane.picture.place { return pane.shown }
        return still
    }

    private func drawBars() {
        let place = viewer.place
        let (picture, position) = (place.picture, place.position.map(texts.resolve))
        let top = ViewerTopLook(
            title: picture.title, details: picture.details, position: position, close: texts.resolve(L10n.app_close))
        let isSharing = model?.files.isSharing(place.picture.place) == true
        let progress = context.flatMap { FileWords.progress(viewer.download, in: $0) }
        let bottom = ViewerBottomLook(
            isPlaying: viewer.moving == nil ? nil : player?.isPlaying ?? false,
            play: texts.resolve(MovingPicture.button(isPlaying: player?.isPlaying == true)),
            share: texts.resolve(L10n.mobile_files_share),
            busy: isSharing ? texts.resolve(progress ?? L10n.mobile_viewer_loading) : nil,
            isOn: !place.isGone)
        let said = saying(progress.map(texts.resolve))
        if looks.top != top {
            looks.top = top
            showTop()
        }
        if looks.bottom != bottom {
            looks.bottom = bottom
            self.bottom.words.show(
                ViewerBottom(look: bottom) { [weak self] in
                    _ = self?.playOrPause()
                } share: { [weak self] in
                    self?.askShare()
                })
        }
        if looks.said != said {
            if (looks.said?.picture?.retry == nil) != (said.picture?.retry == nil) { retryCame = RestClock.now() }
            if (looks.said?.older?.retry == nil) != (said.older?.retry == nil) { olderCame = RestClock.now() }
            looks.said = said
            showSaid()
        }
        drawEar(position, said)
        view.setNeedsLayout()
    }

    private func showTop() {
        guard let look = looks.top else { return }
        let act: () -> Void = { [weak self] in self?.close() }
        top.words.show(
            ViewerTop(look: look, scrolls: isShort.top, close: act),
            as: ViewerTop(look: look, scrolls: false, close: act))
    }

    private func showSaid() {
        guard let look = looks.said else { return }
        let retry: () -> Void = { [weak self] in self?.retry() }
        let older: () -> Void = { [weak self] in self?.retryOlder() }
        said.isHidden = look.isEmpty
        said.words.show(
            ViewerSaid(look: look, isShort: isShort.said, retry: retry, retryOlder: older),
            as: ViewerSaid(look: look, isShort: false, retry: retry, retryOlder: older))
    }

    /// The words lie between the bars, whether those are shown or not, and on the lower part of the picture. The upper
    /// bar gives way to them: it scrolls, and nothing that is cut there turns its sense.
    private func placeBars() {
        let size = view.bounds.size
        guard size.width > 0 else { return }
        let safe = insets
        let inner = size.width - safe.left - safe.right
        let whole = top.words.size(width: inner).height
        let bottomHeight = bottom.words.size(width: inner).height + safe.bottom
        bottom.place(
            CGRect(x: 0, y: size.height - bottomHeight, width: size.width, height: bottomHeight),
            UIEdgeInsets(top: 0, left: safe.left, bottom: safe.bottom, right: safe.right))
        let (left, right) = (max(safe.left, 12), max(safe.right, 12))
        let isLarge = traitCollection.preferredContentSizeCategory.isAccessibilityCategory
        let width = min(size.width - left - right, isLarge ? .infinity : 480)
        let words = said.isHidden ? 0 : said.words.size(width: width).height
        let above = bottom.frame.minY - safe.top - 16
        func most(_ part: CGFloat) -> CGFloat { max(size.height * part - safe.top, 48) }
        let topHeight = min(whole, most(Self.mostTop), max(above - words, most(Self.leastTop)))
        if isShort.top != (whole > topHeight) {
            isShort.top.toggle()
            showTop()
        }
        top.place(
            CGRect(x: 0, y: 0, width: size.width, height: safe.top + topHeight),
            UIEdgeInsets(top: safe.top, left: safe.left, bottom: 0, right: safe.right))
        let room = max(0, above - topHeight)
        if isShort.said != (words > room) {
            isShort.said.toggle()
            showSaid()
        }
        let height = min(words, room)
        said.place(
            CGRect(
                x: left + (size.width - left - right - width) / 2, y: bottom.frame.minY - 8 - height, width: width,
                height: height))
        placeEar()
    }

    /// Where nothing else is shown: a finger that looks for the buttons with VoiceOver finds the first element that lies
    /// under it, and the picture is the first of all. Where the bars leave less than a finger needs, it lies over the
    /// first of the words between them: the buttons are lower.
    private func placeEar() {
        let from = areBarsShown ? top.frame.maxY : 0
        let to = !said.isHidden ? said.frame.minY : areBarsShown ? bottom.frame.minY : view.bounds.height
        ear.frame = CGRect(x: 0, y: from, width: view.bounds.width, height: max(44, to - from))
    }

    // What is said

    private func saying(_ progress: String?) -> ViewerSaidLook {
        let (place, state) = (viewer.place, viewer.state)
        var look = ViewerSaidLook()
        let retry = texts.resolve(L10n.room_timeline_retry)
        var loads: Set<Load> = []
        switch state {
        case .there: break
        case .loading:
            loads.insert(.picture)
            if isSlow(.picture, place) {
                look.picture = ViewerSaidLook.Line(
                    words: progress ?? texts.resolve(L10n.mobile_viewer_loading),
                    sign: FileWords.share(viewer.download).map { .part($0) } ?? .ring)
            }
        case .failed(let why):
            look.picture = ViewerSaidLook.Line(
                words: texts.resolve(why.text), sign: .error, retry: why.mayPass ? retry : nil)
        case .notAPicture, .tooLarge, .gone:
            // One that is shared all the same is loaded then.
            if case .failed(let why) = viewer.download, state == .tooLarge {
                look.picture = ViewerSaidLook.Line(words: texts.resolve(why.text), sign: .error)
            } else if let progress, state == .tooLarge {
                look.picture = ViewerSaidLook.Line(
                    words: progress, sign: FileWords.share(viewer.download).map { .part($0) } ?? .ring)
            } else {
                look.picture = state.words.map { ViewerSaidLook.Line(words: texts.resolve($0), sign: .error) }
            }
        }
        switch place.older {
        case .loading?:
            loads.insert(.older)
            if isSlow(.older, place) {
                look.older = place.older?.words.map { ViewerSaidLook.Line(words: texts.resolve($0), sign: .ring) }
            }
        case .failed?:
            look.older = place.older?.words.map {
                ViewerSaidLook.Line(words: texts.resolve($0), sign: .error, retry: retry)
            }
        case .more?, .nothing?, nil: break
        }
        for load in waits.keys where !loads.contains(load) { waits.removeValue(forKey: load)?.draws.cancel() }
        // The newest word of what the person asked for. "Share" is there to try again.
        if let why = viewer.notShared, state != .gone {
            look.picture = ViewerSaidLook.Line(words: texts.resolve(why), sign: .error)
        }
        return look
    }

    /// It has loaded for so long that this is said.
    private func isSlow(_ load: Load, _ place: ViewerPlace) -> Bool {
        if let wait = waits[load], wait.place == place.picture.place {
            return RestClock.now() - wait.since >= Self.quiet
        }
        waits[load]?.draws.cancel()
        waits[load] = Wait(
            place: place.picture.place,
            draws: Task { [weak self] in
                do { try await RestClock.wait(RestClock.now() + Self.quiet) } catch { return }
                self?.draw()
            })
        return false
    }

    private func retry() {
        guard let retryCame, RestClock.now() - retryCame >= QuestionGate.delay else { return }
        viewer.retry()
    }

    private func retryOlder() {
        guard let olderCame, RestClock.now() - olderCame >= QuestionGate.delay else { return }
        turn(.older)
    }

    // By ear

    private func drawEar(_ position: String?, _ said: ViewerSaidLook) {
        let picture = viewer.picture
        ear.accessibilityLabel = [texts.resolve(L10n.preview_image), picture.title, picture.details]
            .compactMap { $0 }.joined(separator: ", ")
        let zoom = context.map { texts.resolve(ViewerWords.scale(pane.zoom, in: $0)) }
        let state = said.picture?.words ?? viewer.state.words.map(texts.resolve)
        ear.accessibilityValue = [position, state, said.older?.words, zoom].compactMap { $0 }.joined(separator: ", ")
        var actions: [(LocalizedText, @MainActor (ViewerPage) -> Void)] = []
        if let moving = viewer.moving, moving.plays {
            actions.append((MovingPicture.button(isPlaying: player?.isPlaying == true), { _ = $0.playOrPause() }))
        }
        if viewer.place.turns.contains(.older) {
            actions.append((L10n.room_timeline_image_previous, { $0.turn(.older) }))
        }
        if viewer.place.turns.contains(.newer) { actions.append((L10n.room_timeline_image_next, { $0.turn(.newer) })) }
        for step in ViewerStep.allCases where pane.can(step) {
            if let name = step.name { actions.append((name, { $0.step(step) })) }
        }
        ear.accessibilityCustomActions = actions.map { name, act in
            UIAccessibilityCustomAction(name: texts.resolve(name)) { [weak self] _ in
                if let self { act(self) }
                return self != nil
            }
        }
    }

    /// The name of another picture, and a sentence that has come, once each. Of two announcements in one turn one can be
    /// lost.
    private func tell(_ place: ViewerPlace) {
        let sentence = sentence(place)
        defer { told = (place.picture.place, sentence) }
        guard let told else { return }
        var words: [String] = []
        if told.place != place.picture.place {
            words = [place.picture.title] + [place.position].compactMap { $0.map(texts.resolve) }
        }
        if let sentence, sentence != told.said || !words.isEmpty { words.append(texts.resolve(sentence)) }
        if !words.isEmpty { Say.words(words.joined(separator: ", "), in: texts) }
    }

    /// What is on screen of it now, but no numbers that change by themselves.
    private func sentence(_ place: ViewerPlace) -> LocalizedText? {
        if let older = place.older?.words, looks.said?.older != nil { return older }
        guard looks.said?.picture != nil else { return nil }
        if let why = viewer.notShared, !place.isGone { return why }
        if case .loading = viewer.state { return L10n.mobile_viewer_loading }
        if case .failed(let why) = viewer.download { return why.text }
        return viewer.state.words
    }

    @objc private func earChanged() { showBars(areBarsShown || needsBars()) }

    override func accessibilityPerformEscape() -> Bool {
        close()
        return true
    }

    // The fingers

    private func step(_ step: ViewerStep) {
        viewer.stays()
        pane.step(step)
        drawBars()
    }

    @objc private func tappedTwice(_ tap: UITapGestureRecognizer) {
        viewer.stays()
        pane.doubleTapped(at: tap.location(in: stage))
        drawBars()
    }

    @objc private func tapped() {
        viewer.stays()
        showBars(!areBarsShown)
    }

    private var hasFocus: Bool {
        var at: UIFocusEnvironment? = UIFocusSystem.focusSystem(for: view)?.focusedItem
        while let one = at, one !== top, one !== bottom { at = one.parentFocusEnvironment }
        return at != nil
    }

    private func showBars(_ asked: Bool) {
        let isShown = asked || needsBars() || hasFocus
        guard isShown != areBarsShown else { return }
        areBarsShown = isShown
        UIView.animate(withDuration: 0.2) {
            for bar in [self.top, self.bottom] { bar.alpha = isShown ? 1 : 0 }
            self.setNeedsStatusBarAppearanceUpdate()
        }
        for bar in [top, bottom] {
            bar.isUserInteractionEnabled = isShown
            bar.accessibilityElementsHidden = !isShown
        }
        placeEar()
    }

    func gestureRecognizerShouldBegin(_ gesture: UIGestureRecognizer) -> Bool {
        guard gesture === pan else { return true }
        // Beside the system's sheet a finger closes that alone.
        guard presentedViewController == nil else { return false }
        let speed = pan.velocity(in: view)
        guard !isLeaving, let way = SwipeRules.kind(CGSize(width: speed.x, height: speed.y), pane.zoom) else {
            return false
        }
        self.way = way
        return true
    }

    @objc private func panned() {
        let (by, speed, size) = (pan.translation(in: view), pan.velocity(in: view), view.bounds.size)
        switch (pan.state, way) {
        case (.began, .sideways):
            catchSlide()
            start = x
            draw(x: start + by.x)
        case (.changed, .sideways): draw(x: start + by.x)
        case (.began, .down):
            catchSlide()
            x = 0
            placePanes()
            viewer.stays()
            draw(down: by)
        case (.changed, .down): draw(down: by)
        case (.ended, .sideways):
            guard let way = SwipeRules.turn(x: start + by.x, speed: speed.x, width: size.width, pane.zoom) else {
                viewer.stays()
                return back()
            }
            turn(way, speed: speed.x)
        case (.ended, .down) where SwipeRules.closes(y: by.y, speed: speed.y, height: size.height, pane.zoom):
            slideAway(speed.y)
        case (.ended, _), (.cancelled, _), (.failed, _): back()
        default: break
        }
    }

    /// The picture goes with the finger, and the room comes to light.
    private func draw(down by: CGPoint) {
        let part = min(1, max(0, by.y) / max(1, view.bounds.height))
        let scale = 1 - 0.4 * part
        pane.transform = CGAffineTransform(translationX: by.x, y: max(0, by.y)).scaledBy(x: scale, y: scale)
        ground.alpha = 1 - min(1, 1.5 * part)
        let shown = max(0, 1 - 6 * part)
        for bar in [top, bottom] where areBarsShown { bar.alpha = shown }
        said.alpha = shown
    }

    private func back() {
        x = 0
        animate(speed: 0) {
            self.placePanes()
            self.ground.alpha = 1
            for bar in [self.top, self.bottom] where self.areBarsShown { bar.alpha = 1 }
            self.said.alpha = 1
        }
    }

    /// The model is closed at once, the page when the picture has left it.
    private func slideAway(_ speed: CGFloat) {
        isLeaving = true
        close()
        ends()
        let isShort = reducesMotion()
        UIView.animate(withDuration: isShort ? 0.15 : 0.25, delay: 0, options: .curveEaseOut) {
            if isShort {
                self.view.alpha = 0
            } else {
                self.pane.transform = self.pane.transform.translatedBy(x: 0, y: self.view.bounds.height * 1.5)
                self.ground.alpha = 0
            }
        } completion: { _ in
            self.isLeaving = false
            self.presentingViewController?.dismiss(animated: false)
        }
    }

    // To the neighbours

    /// By a finger, a key or VoiceOver.
    func turn(_ way: Turn, speed: CGFloat = 0) {
        guard !isLeaving, isWanted() else { return }
        viewer.turn(way)
        if viewer.picture.place == pane.picture.place { back() } else { slide(to: viewer.picture, way, speed: speed) }
        draw()
    }

    private var stride: CGFloat { view.bounds.width + Self.gap }

    private func add(_ pane: PicturePane) {
        stage.insertSubview(pane, belowSubview: ear)
        pane.frame = stage.bounds
        pane.moved = { [weak self, weak pane] in
            guard let self, pane === self.pane else { return }
            viewer.stays()
            drawBars()
        }
    }

    private func side(_ way: Turn) -> PicturePane? {
        guard let next = viewer.neighbour(way) else {
            // The one that slides out has none after a step from a picture that was deleted.
            return sides[way]
        }
        if let side = sides[way], side.picture.place == next.place { return side }
        sides[way]?.removeFromSuperview()
        let side = PicturePane(next)
        add(side)
        side.show(still(next), of: next)
        sides[way] = side
        return side
    }

    /// Under the finger: to a neighbour it goes along, else less and less.
    private func draw(x new: CGFloat) {
        let hasNext = new != 0 && side(new > 0 ? .older : .newer) != nil
        let width = max(1, view.bounds.width)
        x = hasNext ? new : (new < 0 ? -1 : 1) * width * (1 - 1 / (abs(new) * 0.55 / width + 1))
        placePanes()
    }

    private func placePanes() {
        for pane in [pane] + sides.values {
            pane.bounds.size = stage.bounds.size
            pane.center = CGPoint(x: stage.bounds.midX, y: stage.bounds.midY)
        }
        pane.transform = CGAffineTransform(translationX: x, y: 0)
        for (way, side) in sides {
            side.transform = CGAffineTransform(translationX: way == .older ? x - stride : x + stride, y: 0)
        }
    }

    /// A slide that a finger comes into stands where it is on screen.
    private func catchSlide() {
        guard !sides.isEmpty, let shown = pane.layer.presentation() else { return }
        slides += 1
        x = shown.affineTransform().tx
        for pane in [pane] + sides.values { pane.layer.removeAllAnimations() }
        placePanes()
    }

    private func slide(to picture: ViewerPicture, _ way: Turn, speed: CGFloat = 0) {
        let old = pane
        let new: PicturePane
        if let side = sides[way], side.picture.place == picture.place {
            new = side
        } else {
            sides[way]?.removeFromSuperview()
            new = PicturePane(picture)
            add(new)
        }
        for (other, side) in sides where other != way { side.removeFromSuperview() }
        player?.stop()
        (player, plays) = (nil, nil)
        pane = new
        new.show(still(picture), of: picture)
        guard view.window != nil, !reducesMotion() else {
            (sides, x) = ([:], 0)
            placePanes()
            return fade(from: old, to: new)
        }
        sides = [way == .older ? .newer : .older: old]
        x += way == .older ? -stride : stride
        UIView.performWithoutAnimation { placePanes() }
        x = 0
        animate(speed: speed) { self.placePanes() }
    }

    private func fade(from old: PicturePane, to new: PicturePane) {
        old.transform = .identity
        new.alpha = 0
        UIView.animate(withDuration: 0.2) {
            new.alpha = 1
            old.alpha = 0
        } completion: { _ in
            old.removeFromSuperview()
        }
    }

    /// The neighbours go when all stands still.
    private func animate(speed: CGFloat, _ change: @escaping () -> Void) {
        slides += 1
        let number = slides
        let way = max(1, abs(pane.transform.tx))
        UIView.animate(
            withDuration: reducesMotion() ? 0.15 : 0.35, delay: 0, usingSpringWithDamping: 1,
            initialSpringVelocity: min(30, abs(speed) / way), options: [.allowUserInteraction, .beginFromCurrentState],
            animations: change
        ) { _ in
            guard number == self.slides else { return }
            for side in self.sides.values { side.removeFromSuperview() }
            self.sides = [:]
        }
    }

    // Moving pictures

    /// Only the shown one plays, while its whole picture is in memory: in the background and after a warning that goes,
    /// and with it the player. Under the sheet it stands still and goes on from there.
    private func drawPlayer() {
        guard let moving = viewer.moving, moving.plays, pictures.large(viewer.picture) != nil, let file = viewer.loaded
        else {
            player?.stop()
            player = nil
            return
        }
        let isAsked = plays ?? MovingPicture.startsAlone(reducesMotion: reducesMotion())
        guard isAsked, model?.files.handed == nil else {
            player?.stop()
            return
        }
        if player == nil {
            let new = MovingPlayer(file.path, moving)
            new.show = { [weak self] in self?.showFrame($0) }
            new.ended = { [weak self] in
                self?.plays = false
                self?.draw()
            }
            player = new
        }
        player?.play()
    }

    private func showFrame(_ frame: UIImage) { pane.show(frame, of: pane.picture) }

    @discardableResult
    private func playOrPause() -> Bool {
        guard viewer.moving != nil else { return false }
        viewer.stays()
        plays = player?.isPlaying != true
        draw()
        return true
    }

    // "Share"

    private func askShare() {
        viewer.stays()
        model?.files.share(viewer.picture.place)
    }

    private func shareFile() {
        guard let files = model?.files else { return }
        guard let handed = files.handed, case .share(let copy) = handed.how else {
            share?.end()
            share = nil
            return
        }
        guard share?.number != handed.number else { return }
        share?.end()
        share = ViewerShare(handed.number, copy, over: self) { [weak self] in
            guard let self else { return .null }
            // The button stands at the end of the lower bar.
            return CGRect(x: bottom.frame.maxX - max(insets.right, 4) - 44, y: bottom.frame.minY, width: 44, height: 44)
        } gone: { [weak files] in
            files?.close(handed.number)
        }
    }

    // A keyboard

    override var canBecomeFirstResponder: Bool { true }

    override var keyCommands: [UIKeyCommand]? {
        let keys: [(String, Selector)] = [
            (UIKeyCommand.inputLeftArrow, #selector(older)), (UIKeyCommand.inputRightArrow, #selector(newer)),
            (UIKeyCommand.inputEscape, #selector(escape)), (" ", #selector(space)),
        ]
        return keys.map { input, act in
            let key = UIKeyCommand(input: input, modifierFlags: [], action: act)
            key.wantsPriorityOverSystemBehavior = true
            return key
        }
    }

    /// The page keeps the keys under the system's sheet.
    private func byKey(_ act: () -> Void) { if presentedViewController == nil { act() } }

    @objc private func older() { byKey { turn(.older) } }
    @objc private func newer() { byKey { turn(.newer) } }
    @objc private func escape() { byKey { close() } }
    @objc private func space() { byKey { playOrPause() } }
}

extension ViewerPage: CustomReflectable {
    /// `dump` would print the names.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// The system's sheet for one file, over the viewer or a room.
@MainActor
final class ViewerShare {
    /// So long an entry of the sheet may go on with the file without a word after the sheet has gone.
    private static let grace = Duration.seconds(2)
    private static let pause = Duration.milliseconds(100)

    let number: Int
    private let sheet: UIActivityViewController
    private weak var page: UIViewController?
    private let come: () -> Void
    private let gone: () -> Void
    private var asked: ContinuousClock.Instant?
    private var hasCome = false
    private var isDone = false
    private var missed: ContinuousClock.Instant?
    private var watch: Task<Void, Never>?

    init(
        _ number: Int, _ copy: URL, over page: UIViewController, isDark: Bool = true,
        from place: @escaping @MainActor () -> CGRect, come: @escaping () -> Void = {}, gone: @escaping () -> Void
    ) {
        (self.number, self.page, self.come, self.gone) = (number, page, come, gone)
        sheet = UIActivityViewController(activityItems: [copy], applicationActivities: nil)
        // As dark as the page under it, through which it shines.
        if isDark { sheet.overrideUserInterfaceStyle = .dark }
        sheet.completionWithItemsHandler = { [weak self] _, _, _, _ in self?.isDone = true }
        // Only a larger screen points at something.
        sheet.popoverPresentationController?.sourceView = page.view
        sheet.popoverPresentationController?.sourceRect = place()
        watch = Task { [weak self] in
            while !Task.isCancelled {
                guard self?.look() == true else { return }
                do { try await Task.sleep(for: Self.pause) } catch { return }
            }
        }
    }

    /// The system tells of its end in one case and not in another, so it is looked for. False: it is over.
    private func look() -> Bool {
        guard let page else { return false }
        // Of its own, or of an entry that was chosen in it.
        if page.presentedViewController != nil {
            if !hasCome, sheet.presentingViewController != nil {
                hasCome = true
                come()
            }
            missed = nil
            return true
        }
        if !hasCome, !isDone {
            // The system takes a moment to show it. Not while the page itself is on its way.
            let isAsked = asked.map { ContinuousClock.now - $0 < Self.grace } ?? false
            if !isAsked, page.viewIfLoaded?.window != nil, !page.isBeingPresented, !page.isBeingDismissed {
                asked = .now
                page.present(sheet, animated: true)
            }
            return true
        }
        let since = missed ?? .now
        missed = since
        // An entry like "Save Image" still reads the file then.
        guard isDone || ContinuousClock.now - since >= Self.grace else { return true }
        gone()
        return false
    }

    /// Somebody else has taken the file away.
    func end() {
        watch?.cancel()
        // It may still be on its way.
        if asked != nil { RoomOver.leave(sheet, keepsAsking: true) }
    }
}
