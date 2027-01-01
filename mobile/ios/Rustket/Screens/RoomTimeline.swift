import RustketCore
import RustketKit
import SwiftUI
import os

/// The page of a room below its bar: the list of its messages, while there is one, and the composer. What stands above
/// the messages, or in their place, lies over it.
struct RoomTimeline: UIViewControllerRepresentable, Unprinted {
    /// What the list shows.
    struct List: Unprinted {
        let view: RustketKit.TimelineView
        /// The list's last line; nil: there is none.
        let end: RoomEnd?
        /// Of the model's reading.
        let target: RustketKit.ScrollTarget?
        /// The line that is lit.
        let lit: String?
    }

    /// Another one needs another identity.
    let model: RoomModel
    /// Nil: there are no messages to show.
    let list: List?
    let drawing: TimelineDrawing
    let value: ComposerValue
    /// The line over the field when not all of what was put in had room.
    let tooLong: String
    /// Of what lies over the messages, of the viewer and of a file, and whether there are chosen files. Another answer
    /// brings the page up to date.
    let over: [Int?]
    /// How the size of a file is written.
    let sizes: RowContext?
    /// Of the account's encryption: its rooms may be opening.
    let opensKeys: Bool
    /// It has its keys.
    let hasKeys: Bool
    /// What lies over the page's upper end and over the composer.
    let top: CGFloat
    let bottom: CGFloat
    let stands: (ComposerPlace) -> Void
    /// Tells a sentence by ear.
    let say: @MainActor (LocalizedText) -> Void
    let open: @MainActor (URL) -> Void
    let goToQuoted: @MainActor (_ quoted: String, _ message: String) -> Void
    let markUnread: @MainActor (_ message: String) -> Void
    let openThread: @MainActor (_ message: String, _ atMs: Int64, _ toWrite: Bool) -> Void
    /// What lay over the page has gone, and it was no thread of one of its lines.
    let comesBack: @MainActor () -> Void
    /// Opens a card or a report; `back`: brings VoiceOver to where it was.
    let person: @MainActor (_ ask: PersonAsk, _ message: String?, _ back: @escaping @MainActor () -> Void) -> Void
    /// To the app's page in the system's settings.
    let openSettings: @MainActor () -> Void
    /// Opens the page for the encryption password; `back` as above. False: it does not come.
    let unlock: @MainActor (_ back: @escaping @MainActor () -> Void) -> Bool

    /// For what is said of files.
    fileprivate var context: RowContext? {
        model.header.map {
            RowContext($0, formats: drawing.formats.rows, texts: drawing.texts, me: nil, now: RowClock.now)
        }
    }

    func makeCoordinator() -> RoomKeeper { RoomKeeper(model) }

    func makeUIViewController(context: Context) -> WritingController {
        let acts = drawing.acts
        acts.loadOlder = { [weak model] in model?.loadOlder() }
        acts.show = { [weak model] in model?.showAnyway($0) }
        acts.uncover = { [weak model] in model?.openSpoilers(of: $0) }
        acts.retry = { [weak model] in model?.writing.retry($0) }
        acts.discard = { [weak model] in model?.writing.discard($0) }
        acts.quote = { [weak model] in model?.quote($0, atMs: $1) }
        acts.copy = { [weak keeper = context.coordinator] in keeper?.copy($0, $1) }
        let over = context.coordinator.over
        acts.selectText = { [weak over] in over?.text($0, $1) }
        acts.openPicture = { [weak over] in over?.picture($0) }
        acts.tapFile = { [weak over] in over?.tap($0) }
        acts.shareFile = { [weak over] in over?.share($0) }
        acts.files = model.files
        acts.does = { [weak over] in over?.does($0, $1, $2) }
        acts.react = { [weak over] in over?.react($0, $1, $2) }
        acts.pick = { [weak over] in over?.picker($0, $1) }
        acts.more = { [weak over] in over?.entries($0, $1, $2) }
        acts.chip = { [weak over] in over?.tap($0, $1) }
        acts.showWho = { [weak over] in over?.who($0) }
        acts.person = { [weak over] in over?.person($0, $1) }
        acts.unlock = { [weak keeper = context.coordinator] in keeper?.unlock(nil) }
        acts.unlockRow = { [weak keeper = context.coordinator] in keeper?.unlock($0) }
        acts.partner = { [weak over] in over?.showPerson(.partner, nil, back: $0) }
        acts.offers = { [weak model] in model?.openMenu($0) }
        acts.state = { [weak model] in model?.state(of: $0) }
        acts.isDeleted = { [weak model] in model?.isDeleted($0, atMs: $1) ?? true }
        acts.isRetrying = { [weak model] in model?.writing.isRetrying($0) ?? false }
        acts.open = open
        acts.goToQuoted = goToQuoted
        acts.openThread = { [weak keeper = context.coordinator] in keeper?.opensThread($0, $1, toWrite: false) }
        context.coordinator.update(self)
        return context.coordinator.page
    }

    func updateUIViewController(_ page: WritingController, context: Context) {
        let keeper = context.coordinator
        page.update.show(in: page) { [weak keeper] in keeper?.update(self) }
    }

    static func dismantleUIViewController(_ page: WritingController, coordinator: RoomKeeper) {
        page.update.drop()
        coordinator.goes()
    }
}

/// Holds the page of one model: makes the list and lets it go, and stands between the field and the room's composer.
@MainActor
final class RoomKeeper {
    let page = WritingController()
    private weak var model: RoomModel?
    private var link: RoomField?
    private var value = ComposerValue()
    private var tooLong = String()
    private var say: @MainActor (LocalizedText) -> Void = { _ in }
    private var texts: Texts?
    /// For what is said of files.
    private var context: RowContext?
    private var unput: Unput?
    /// What lies over the messages.
    let over: RoomOver
    /// The files that are chosen, and their sheet.
    let files: SendOver
    /// The choice of a quote whose bar has come.
    private var chosen: ComposerModel.Chosen?
    /// Of the edits that the person has chosen the last one for which the field was given the keyboard.
    private var begun: Int
    /// The line of the message whose edit was ended by the button in its bar.
    private var left: String?
    private var openThread: @MainActor (String, Int64, Bool) -> Void = { _, _, _ in }
    private var isBack: @MainActor () -> Void = {}
    private var opensKeys: @MainActor (@escaping @MainActor () -> Void) -> Bool = { _ in false }
    /// The line of the message whose thread lies over the page.
    private var opened: String?

    /// Something did not get into the text. The line about it stays until a message comes back, which has a line of its
    /// own, or until the text is shorter: if there was no room; another one: if nothing came to be pasted.
    private struct Unput {
        /// Of the text, in UTF-16 units.
        let length: Int
        /// Whose text it is, and how many failures there were until then.
        let owner: FieldTap?
        let isPaste: Bool

        func stands(with length: Int) -> Bool { isPaste ? length == self.length : length >= self.length }
    }

    init(_ model: RoomModel) {
        self.model = model
        begun = model.writing.edit.begun
        let over = RoomOver(page, model)
        (self.over, files) = (over, SendOver(page, model) { [weak over] in over?.isIdle ?? true })
        page.loadViewIfNeeded()
        page.isTopOptional = true
        let field = page.field
        // In the same turn on both ways: a key between two turns would be lost.
        link = RoomField(model.writing) { [weak field] in
            field?.replace($0, version: $1)
        } write: { [weak field] in
            field?.write($0, version: $1)
        }
        link?.forgetsUndo = { [weak field] in field?.forgetUndo() }
        field.typed = { [weak self] in self?.typed($0, $1, $2) }
        field.sent = { [weak self] in self?.sent($0, $1) }
        // Blank there is nothing that could go out by mistake but the question whether the message is to be deleted.
        field.sentBlank = { [weak self, weak model] in
            guard let value = self?.page.composer.value, value.edit != nil else { return }
            model?.saveEdit(for: value.tap)
        }
        field.wasCut = { [weak self] in self?.didNotPut(isPaste: false) }
        field.staysHere = { [weak model] in model?.writing.textStaysHere ?? true }
        field.pasteFailed = { [weak self] in self?.didNotPut(isPaste: true) }
        page.toNewest = { [weak self, weak model] in
            // It comes under a finger that taps once more, too: the place in the list would be lost.
            guard let self, page.timeline?.drawing.acts.isResting != true else { return }
            linesMove()
            model?.reading.goToNewest()
        }
        page.isFree = { [weak self] in
            self.map { $0.over.isIdle && $0.files.isIdle && $0.model?.isUnderPerson != true } ?? true
        }
        page.composer.attachOpened = { [weak self] in self?.files.touched() }
        page.composer.attaches = { [weak self] in self?.files.choose($0) }
        field.pastedPictures = { [weak self] in self?.files.paste($0) }
        page.composer.uploadActs = UploadActs { [weak model] in
            model?.uploads.share(of: $0)
        } percent: { [weak self] in
            self?.texts?.resolve(L10n.mobile_uploads_progress(percent: "\($0)")) ?? String()
        } act: { [weak self, weak model] act, id in
            self?.linesMove()
            switch act {
            case .cancel: model?.uploads.cancel(id)
            case .retry: model?.uploads.retry(id)
            case .discard: model?.uploads.discard(id)
            }
        }
        page.composer.hides = { [weak self] in
            self?.page.leaveField()
            self?.linesMove()
        }
        page.composer.setsAlso = { [weak model] in model?.sendAlsoToRoom($0) }
        page.fieldCame = { [weak model] in model?.writing.fieldHasFocus() }
        page.comesBack = { [weak self] in
            self?.comesBack()
            self?.files.follow()
        }
        page.composer.removes = { [weak self, weak model] in
            self?.linesMove()
            model?.writing.composer.removeQuote($0)
        }
        page.composer.endsEdit = { [weak self, weak model] in
            self?.linesMove()
            let line = model?.writing.edit.line
            model?.endEdit()
            // Else a question is there now.
            if model?.writing.edit.isOpen == false { self?.left = line }
        }
        // By ear nothing else says that "Send" has sent nothing.
        page.composer.unseenCame = { [weak self] bar in
            if let texts = self?.texts { Say.words(bar.spoken, in: texts) }
        }
        page.composer.alsoCame = { [weak self] also in
            if let texts = self?.texts { Say.words(also.text, in: texts) }
        }
        page.composer.cancels = { [weak self, weak model] in
            self?.linesMove()
            model?.writing.composer.stopLoading()
        }
        page.composer.unlocks = { [weak self] in self?.unlock(nil) }
        chosen = model.writing.composer.chosen
        page.agreed = { [weak model] in model?.writing.agree($0) }
        page.gate.seen = { [weak self] in
            if case .question(let why) = self?.model?.writing.line { self?.say(ComposerLine.text(of: why)) }
        }
        model.files.says = { [weak self] said in
            switch said {
            case .sentence(let sentence): self?.say(sentence)
            case .loading(let state):
                if let words = self?.context.flatMap({ FileWords.progress(state, in: $0) }) { self?.say(words) }
            }
        }
        page.log = { Logger(subsystem: LogForwarder.subsystem, category: "app").info("\($0, privacy: .public)") }
    }

    func update(_ new: RoomTimeline) {
        (value, tooLong, say, texts) = (new.value, new.tooLong, new.say, new.drawing.texts)
        page.stands = new.stands
        over.markUnread = new.markUnread
        over.opensPerson = new.person
        over.drawing = new.drawing
        context = new.context
        new.drawing.acts.context = context
        (openThread, isBack, opensKeys) = (new.openThread, new.comesBack, new.unlock)
        over.replyInThread = { [weak self] in self?.opensThread($0, $1, toWrite: true) }
        page.cover(top: new.top, bottom: new.bottom)
        show(new.list, new.drawing)
        let encryption = model?.header?.encryption
        let key = encryption?.key
        page.timeline?.keepsOn(
            opens: new.opensKeys, waits: key == .waitingKeys || key == .failed,
            // Encrypted no longer, it does not say whether its key is there for the old messages.
            mayWait: encryption?.encrypted == false && new.hasKeys)
        show()
        (files.drawing, files.sizes, files.openSettings) = (new.drawing, new.sizes, new.openSettings)
        over.follow()
        files.follow()
    }

    /// The page goes for good. What stands in its field is the model's.
    func goes() {
        page.timeline?.goes()
        over.goes()
        files.goes()
        link?.ends()
        link = nil
    }

    // The list

    private func linesMove() { page.timeline?.drawing.acts.linesMove() }

    private func show(_ list: RoomTimeline.List?, _ drawing: TimelineDrawing) {
        guard let list, let model else { return page.show(nil) }
        let controller = page.timeline ?? made(drawing, model)
        controller.show(list.view, drawing, end: list.end)
        page.show(controller)
        controller.go(to: list.target)
        controller.lit = list.lit
    }

    private func made(_ drawing: TimelineDrawing, _ model: RoomModel) -> TimelineController {
        let controller = TimelineController(drawing, place: model.place)
        controller.witness.reading = model.reading
        controller.topShown = { [weak model] in model?.topReached($0) }
        controller.leaves = { [weak model] in model?.keep($0, epoch: $1) }
        return controller
    }

    // The encryption password

    /// `row`: the id of the message that was tapped.
    func unlock(_ row: String?) {
        page.keepCovered()
        let line = row.map(RoomModel.line(ofMessage:))
        let isOpen = opensKeys { [weak self] in if let line { self?.over.brings(to: line) } }
        if isOpen { page.timeline?.keeps(line) }
    }

    // The thread of a message

    func opensThread(_ id: String, _ atMs: Int64, toWrite: Bool) {
        openThread(id, atMs, toWrite)
        if model?.isUnderPage == true { opened = "m:\(id)" }
    }

    /// The thread has gone, whoever closed it.
    private func comesBack() {
        guard let line = opened else { return isBack() }
        opened = nil
        if let list = page.timeline, let cell = list.cell(list.drawing.acts.back(to: line)) { Say.changed(cell) }
    }

    // The text of a message

    func copy(_ id: String, _ atMs: Int64) {
        guard let text = model?.copy(id, atMs: atMs) else { return }
        Clipboard.put(text.words, staysHere: text.staysHere)
        say(text.isCut ? L10n.room_timeline_copied_beginning : L10n.room_timeline_copied)
    }

    // The composer

    private func show() {
        // The page slides away: the edit that has ended with it, or the draft, stands there until it is gone.
        if model?.isLeft == true { return page.leaveField() }
        var value = value
        let old = page.composer.value
        // A message that had to wait for older pages takes the text away without a tap, or says why it does not go.
        if let unput, !unput.stands(with: page.field.textStorage.length) || !isOwner(unput.owner) {
            self.unput = nil
        }
        // What waits for older pages can be stopped only there.
        if let unput, value.hasField, value.line?.cancel == nil {
            let words = unput.isPaste ? texts?.resolve(L10n.mobile_composer_paste_failed) : tooLong
            value.line = words.map { ComposerValue.Line(kind: .note, text: $0) } ?? value.line
        }
        let isAwaited = value.line?.kind == .error || value.line?.cancel != nil
        let isNew = isAwaited && value.line != old.line
        // The bar moves the lines above it.
        if let new = value.chosen, new != chosen {
            chosen = new
            linesMove()
        }
        // So do those that come or go by themselves: a tap that was meant for "Cancel" may find a message.
        if old.line?.cancel != nil && value.line?.cancel == nil
            || Set(old.bars.map(\.id)) != Set(value.bars.map(\.id)) || (old.also == nil) != (value.also == nil)
            // A line grows with why it failed.
            || old.uploads != value.uploads
        {
            linesMove()
        }
        if let line = old.edit?.id, value.edit?.id != line, page.composer.isEditHeard { left = line }
        page.field.takesPictures = value.attach != nil
        page.show(value)
        if let stop = page.composer.stop() { Say.changed(stop) }
        followEdit()
        // The person has sent and waits: the keyboard goes for the reason, or for "Cancel", once. The text is in the
        // field again.
        if isNew, !page.place.lineFits {
            linesMove()
            page.field.closeKeyboard()
        }
    }

    /// Where the person is once they came to write, or an edit has begun or ended.
    private func followEdit() {
        guard let edit = model?.writing.edit else { return }
        let value = page.composer.value
        if value.begun != begun, value.edit != nil || !value.hasField {
            begun = value.begun
            left = nil
            if value.edit != nil { page.awaitField() }
        } else if value.wantsField, value.hasField {
            if !page.isFieldAwaited { page.awaitField() }
        } else if !edit.isOpen {
            page.leaveField()
        }
        guard let line = left, value.edit?.id != line else { return }
        left = nil
        // What lies over the list brings VoiceOver back itself.
        guard value.edit == nil, !page.isPresentedOver else { return }
        let row = page.timeline.flatMap { $0.cell($0.drawing.acts.back(to: line)) }
        if let place = row ?? page.composer.editStop { Say.changed(place) }
    }

    /// The button was drawn for the text that stands there. Its lock may be another one since.
    private func isOwner(_ tap: FieldTap?) -> Bool {
        guard let tap, let now = model?.writing.button else { return tap == nil && model == nil }
        return tap.isSame(as: now)
    }

    /// Only what the person has seen goes out: the bars on the page are told, not the quotes of the model.
    private func sent(_ text: String, _ base: UInt64) {
        let composer = page.composer
        // Nothing goes to the room as well unless the box has said so.
        let isKnown = model?.alsoToRoom == composer.value.also?.isOn && composer.isAlsoSeen
        link?.sent(text, base: base, seen: composer.seenQuotes, for: isKnown ? composer.value.tap : nil)
        // The keyboard, or the line, has left the bars or the box no room so far. The text is in the field again, and
        // the next tap finds them seen.
        guard !composer.isAlsoSeen || composer.seenQuotes.count < composer.value.quotes.count else { return }
        linesMove()
        page.field.closeKeyboard()
        composer.showUnseen()
    }

    private func typed(_ text: String, _ base: UInt64, _ withWord: String?) {
        link?.typed(text, base: base, withWord: withWord)
        guard let unput, unput.isPaste || !unput.stands(with: text.utf16.count) else { return }
        self.unput = nil
        show()
    }

    private func didNotPut(isPaste: Bool) {
        unput = Unput(length: page.field.textStorage.length, owner: model?.writing.button, isPaste: isPaste)
        show()
        say(isPaste ? L10n.mobile_composer_paste_failed : L10n.room_composer_cannot_send_too_long)
    }
}

extension RoomKeeper: CustomReflectable {
    /// `dump` would print what was typed.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// Tells the reading that a room without messages is open: one that is unread all the same, as a new group is, would
/// stay so for good. Nothing is seen by it.
struct EmptyRoomWitness: UIViewControllerRepresentable, Unprinted {
    let reading: ReadingModel

    final class Page: UIViewController {
        private(set) lazy var witness = TimelineWitness(self) { nil }

        override func viewDidAppear(_ animated: Bool) {
            super.viewDidAppear(animated)
            witness.appeared {}
        }

        override func viewWillDisappear(_ animated: Bool) {
            super.viewWillDisappear(animated)
            witness.disappears()
        }
    }

    func makeUIViewController(context: Context) -> Page {
        let page = Page()
        page.witness.reading = reading
        page.view.isUserInteractionEnabled = false
        return page
    }

    func updateUIViewController(_ page: Page, context: Context) {}

    static func dismantleUIViewController(_ page: Page, coordinator: ()) { page.witness.goes() }
}
