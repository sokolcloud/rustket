import RustketCore
import RustketKit
import SwiftUI
import UIKit

/// Whose card, or what report, is asked for in a room.
enum PersonAsk: Unprinted {
    /// By `RowAuthor.id`.
    case author(String)
    /// By a user name.
    case named(String)
    /// The other one of a direct message.
    case partner
    case report
    case reportUser
}

/// Shows what the model says lies over the messages of its room, with the room's page as its owner: one at a time, the
/// next one once the last has left the screen.
@MainActor
final class RoomOver {
    /// So long one is waited for that is on its way while the room goes.
    private static let mostWait = Duration.seconds(2)
    /// Or one that the system prepares first: it reads a document before it shows its page. In looks and not in seconds,
    /// since the main thread can stand still for long while it does.
    private static let mostLooks = 300
    private static let pause = Duration.milliseconds(100)

    private enum Kind { case over, viewer, file }

    private struct Shown {
        let number: Int
        let kind: Kind
        /// Where VoiceOver goes after it: to the first of these that can be seen.
        let lines: () -> [String]
        let page: UIViewController
        let isOfEdit: Bool
        /// The keyboard was there.
        let hadKeyboard: Bool
        /// It has something that works on by itself.
        var ends: () -> Void = {}
        /// It was presented.
        var hasCome = false
        /// Since when it is not there though nothing holds it back.
        var isMissed: ContinuousClock.Instant?
    }

    private weak var page: WritingController?
    private weak var model: RoomModel?
    private var shown: Shown?
    /// The system's sheet for a file, which looks after its own end.
    private var sharing: (sheet: ViewerShare, line: String, hadKeyboard: Bool)?
    /// What was chosen in a sheet, for when that has gone.
    private var chosen: (() -> Void)?
    /// What was chosen in the menu of a row, until that has gone.
    private var afterMenu: Task<Void, Never>?
    private var watch: Task<Void, Never>?
    private var question: QuestionAlert?
    /// Of the page. A question about an edit can come where there is no list.
    var drawing: TimelineDrawing?
    /// "Mark unread" ends the page, which is the app's matter.
    var markUnread: @MainActor (String) -> Void = { _ in }
    /// "Reply in thread", which is the app's matter too.
    var replyInThread: @MainActor (String, Int64) -> Void = { _, _ in }
    /// The app opens it, and knows when it has gone.
    var opensPerson: @MainActor (PersonAsk, String?, @escaping @MainActor () -> Void) -> Void = { _, _, _ in }

    init(_ page: WritingController, _ model: RoomModel) { (self.page, self.model) = (page, model) }

    /// Nothing is there, and VoiceOver was brought back from the last one.
    var isIdle: Bool { shown == nil && sharing == nil }

    // What is asked for

    /// Not while something is there: it would go under the person's eyes.
    private func open(_ lay: (RoomModel) -> Void) {
        afterMenu?.cancel()
        guard let model, !model.isCovered else { return }
        lay(model)
        follow()
    }

    func text(_ id: String, _ atMs: Int64) { open { $0.selectText(id, atMs: atMs) } }
    func entries(_ id: String, _ atMs: Int64, _ opening: MenuOpening?) {
        open { $0.showMenu(id, atMs: atMs, with: opening) }
    }
    func picker(_ id: String, _ atMs: Int64) { open { $0.showPicker(id, atMs: atMs) } }
    func who(_ id: String, _ atMs: Int64? = nil) { open { $0.showWho(id, atMs: atMs) } }
    func tap(_ chip: ReactionChip, _ id: String) { open { $0.tap(chip, of: id) } }
    func picture(_ place: FilePlace) { open { $0.openPicture(place) } }
    func tap(_ place: FilePlace) {
        guard let files = model?.files, files.isPreparing(place) else { return open { $0.files.tap(place) } }
        // Its page may be on the way already.
        files.tap(place)
        follow()
    }

    /// Also chosen in the menu of a row, whose end the system tells up to a second later: before that the room counts
    /// as covered, and nothing opens over it. However long that takes, the list's witness sees to the end.
    func share(_ place: FilePlace) {
        guard hasMenu else { return open { $0.files.share(place) } }
        afterMenu?.cancel()
        afterMenu = Task { [weak self] in
            while self?.hasMenu == true {
                do { try await Task.sleep(for: Self.pause) } catch { return }
            }
            // The person may be in a thread by now.
            guard let self, !Task.isCancelled, model?.isUnderPage == false else { return }
            open { $0.files.share(place) }
        }
    }

    private var hasMenu: Bool { page?.timeline?.witness.hasMenu == true }

    func react(_ reaction: QuickReaction, _ id: String, _ atMs: Int64) {
        guard let model, !model.saysGone(id, atMs: atMs) else { return }
        model.react(reaction, to: id, atMs: atMs)
    }

    /// What the row does not do by itself.
    func does(_ entry: MenuEntry, _ id: String, _ atMs: Int64) {
        guard let model, !model.saysGone(id, atMs: atMs) else { return }
        switch entry {
        case .reactions: who(id, atMs)
        case .edit: model.edit(id, atMs: atMs)
        case .copyLink: model.copyLink(id) { Clipboard.put($0, staysHere: false) }
        case .pin: model.change(id, .pin(true), atMs: atMs)
        case .unpin: model.change(id, .pin(false), atMs: atMs)
        case .star: model.change(id, .star(true), atMs: atMs)
        case .unstar: model.change(id, .star(false), atMs: atMs)
        case .markUnread: markUnread(id)
        case .replyThread: replyInThread(id, atMs)
        case .follow: model.follow(true, threadOf: id, atMs: atMs)
        case .unfollow: model.follow(false, threadOf: id, atMs: atMs)
        case .delete: open { $0.askDelete(id, atMs: atMs) }
        case .report: person(.report, id)
        case .reportUser: person(.reportUser, id)
        case .quote, .copyText, .selectText: break
        }
    }

    // About a person

    /// Opens the card or the report. `message`: where it was asked for.
    func person(_ ask: PersonAsk, _ message: String) {
        showPerson(ask, message) { [weak self] in self?.brings(to: RoomModel.line(ofMessage: message)) }
    }

    /// `back`: brings VoiceOver to where it was once nothing lies over the page any more. The first tap counts.
    func showPerson(_ ask: PersonAsk, _ message: String?, back: @escaping @MainActor () -> Void) {
        guard let model, !model.isUnderPerson else { return }
        // By ear no menu has done so.
        page?.keepCovered()
        opensPerson(ask, message, back)
    }

    func brings(to line: String) {
        guard let page, page.viewIfLoaded?.window != nil, model?.isCovered == false, !page.isFieldAwaited,
            let list = page.timeline, let cell = list.cell(list.drawing.acts.back(to: line))
        else { return }
        Say.changed(cell)
    }

    // What is there

    func follow() {
        guard let page else { return }
        if var now = shown {
            let isThere = now.page.presentingViewController != nil
            now.hasCome = now.hasCome || isThere
            if now.hasCome || page.isPresentedOver { now.isMissed = nil } else { now.isMissed = now.isMissed ?? .now }
            shown = now
            if isThere, now.kind == .file { model?.files.hasCome(now.number) }
            let isWanted = wanted(now.kind) == now.number
            if isThere {
                if !isWanted {
                    now.ends()
                    Self.leave(now.page)
                }
                return
            }
            if !now.hasCome {
                // The system holds it back until the menu has gone, or has refused it.
                guard let missed = now.isMissed, missed.duration(to: .now) >= Self.pause * 2 else { return }
                if isWanted {
                    present(now.page, over: page)
                    return
                }
                // It may come all the same.
                Self.leave(now.page, keepsAsking: true)
            }
            hasGone(now, page)
        }
        if let sharing, model?.viewer != nil || model?.files.handed?.number != sharing.sheet.number {
            sharing.sheet.end()
            shareHasGone()
        }
        guard isIdle, let model, model.isOverMessages else { return }
        guard !model.isUnderPage else { return model.closeOver() }
        if let viewer = model.viewer { return show(viewer, of: model, over: page) }
        if let handed = model.files.handed { return show(handed, of: model, over: page) }
        guard let over = model.over else { return }
        var isOfEdit = false
        if case .edit = over.kind { isOfEdit = true }
        guard let drawing = page.timeline?.drawing ?? (isOfEdit ? drawing : nil) else { return model.closeOver() }
        let (next, line) = (made(over, model, drawing), over.line)
        show(
            Shown(
                number: over.number, kind: .over, lines: { [line] }, page: next, isOfEdit: isOfEdit,
                hadKeyboard: false), over: page)
    }

    private func show(_ new: Shown, over page: WritingController) {
        shown = new
        // By ear no menu has done so.
        page.keepCovered()
        if new.kind != .over { page.field.closeKeyboard() }
        present(new.page, over: page)
        look()
    }

    private func show(_ viewer: ViewerModel, of model: RoomModel, over page: WritingController) {
        guard let drawing = page.timeline?.drawing ?? drawing else { return model.closeViewer() }
        let number = viewer.number
        let (first, next) = (
            viewer.picture.place.line,
            ViewerPage(viewer, of: model, drawing) { [weak model] in
                model?.viewer?.number == number
            } closed: { [weak model] in
                model?.closeViewer(number)
            }
        )
        show(
            Shown(
                number: number, kind: .viewer,
                lines: { [viewer.picture.place.line, first] }, page: next, isOfEdit: false,
                hadKeyboard: page.field.isFirstResponder), over: page)
    }

    private func wanted(_ kind: Kind) -> Int? {
        switch kind {
        case .over: model?.over?.number
        case .viewer: model?.viewer?.number
        case .file: model?.files.handed?.number
        }
    }

    private func close(_ old: Shown) {
        switch old.kind {
        case .over: model?.closeOver(old.number)
        case .viewer: model?.closeViewer(old.number)
        case .file: model?.files.close(old.number)
        }
    }

    // A file

    private func show(_ handed: HandedFile, of model: RoomModel, over page: WritingController) {
        let (number, line) = (handed.number, handed.place.line)
        guard let drawing = page.timeline?.drawing ?? drawing else { return model.files.close(number) }
        let hadKeyboard = page.field.isFirstResponder
        if case .share(let copy) = handed.how {
            page.keepCovered()
            page.field.closeKeyboard()
            let sheet = ViewerShare(number, copy, over: page, isDark: false) { [weak page] in
                guard let page, let cell = page.timeline?.cell(line) else { return .null }
                return cell.convert(cell.bounds, to: page.view)
            } come: { [weak files = model.files] in
                files?.hasCome(number)
            } gone: { [weak self, weak files = model.files] in
                files?.close(number)
                self?.shareHasGone()
            }
            sharing = (sheet, line, hadKeyboard)
            return
        }
        let made = FilePages.made(
            handed, of: model.files, drawing, isWanted: { [weak model] in model?.files.handed?.number == number },
            closed: { [weak model] in model?.files.close(number) },
            // The app's own way, over the room and not over this page.
            open: { [weak self, acts = drawing.acts] link in self?.leave(number) { acts.open(link) } },
            share: { [weak self, weak files = model.files] in self?.leave(number) { files?.share(handed.place) } })
        show(
            Shown(
                number: number, kind: .file, lines: { [line] }, page: made.page, isOfEdit: false,
                hadKeyboard: hadKeyboard, ends: made.ends), over: page)
    }

    /// This one closes, and then this happens.
    private func leave(_ number: Int, _ next: @escaping () -> Void) {
        guard let model, model.files.handed?.number == number else { return }
        chosen = next
        model.files.close(number)
        follow()
    }

    private func shareHasGone() {
        guard let sharing, let page else { return }
        self.sharing = nil
        Task {
            // Its way out: until then VoiceOver and the keyboard would find no room.
            let end = ContinuousClock.now + Self.mostWait
            while page.isPresentedOver, .now < end {
                do { try await Task.sleep(for: Self.pause) } catch { return }
            }
            guard isIdle else { return }
            comesBack(to: [sharing.line], hadKeyboard: sharing.hadKeyboard, page)
        }
    }

    private func present(_ next: UIViewController, over page: UIViewController) {
        if let next = next as? SheetPage { next.show(over: page) } else { page.present(next, animated: true) }
    }

    private func hasGone(_ old: Shown, _ page: WritingController) {
        shown = nil
        question?.goes()
        question = nil
        old.ends()
        close(old)
        let chosen = chosen
        self.chosen = nil
        // The question about a link may have taken it away.
        guard !page.isPresentedOver else { return }
        // A file opens only over a room that knows of it.
        page.timeline?.witness.tellPlace()
        chosen?()
        // One that was chosen brings VoiceOver to the field.
        guard isClear(page) else { return }
        if old.isOfEdit, model?.writing.edit.isOpen == true {
            if let stop = page.composer.editStop { Say.changed(stop) }
            return
        }
        comesBack(to: old.lines(), hadKeyboard: old.hadKeyboard, page)
    }

    private func isClear(_ page: WritingController) -> Bool {
        model?.isCovered == false && model?.isUnderPerson != true && !page.isFieldAwaited
            && model?.isUnderPage != true
    }

    private func comesBack(to lines: [String], hadKeyboard: Bool, _ page: WritingController) {
        guard isClear(page) else { return }
        if hadKeyboard { page.bringKeyboardBack() }
        guard let list = page.timeline else { return }
        guard let line = lines.first(where: { lines.count == 1 || list.isInSight($0) }) ?? lines.last,
            let cell = list.cell(list.drawing.acts.back(to: line))
        else { return }
        Say.changed(cell)
    }

    /// The system tells of the end of a sheet in more than one way, and of that of an alert in none.
    private func look() {
        watch?.cancel()
        watch = Task { [weak self] in
            while !Task.isCancelled, self?.shown != nil {
                do { try await Task.sleep(for: Self.pause) } catch { return }
                self?.follow()
            }
        }
    }

    /// The room's page goes for good.
    func goes() {
        watch?.cancel()
        afterMenu?.cancel()
        model?.closeOver()
        shown?.ends()
        if let shown { Self.leave(shown.page, keepsAsking: true) }
        shown = nil
        sharing?.sheet.end()
        sharing = nil
        question?.goes()
        question = nil
    }

    /// `keepsAsking`: until it has gone, also one that comes only later. Nobody else asks it then.
    static func leave(_ page: UIViewController, keepsAsking: Bool = false) {
        if let page = page as? SheetPage { return page.goes() }
        ask(page)
        guard keepsAsking else { return }
        Task {
            var (hasCome, looks) = (page.presentingViewController != nil, mostLooks)
            while looks > 0 {
                do { try await Task.sleep(for: pause) } catch { return }
                if page.presentingViewController != nil {
                    hasCome = true
                    ask(page)
                } else if hasCome {
                    return
                } else {
                    looks -= 1
                }
            }
        }
    }

    /// On its way it takes no word to go.
    private static func ask(_ page: UIViewController) {
        guard !page.isBeingPresented, !page.isBeingDismissed else { return }
        page.presentingViewController?.dismiss(animated: true)
    }

    private func made(_ over: OverRoom, _ model: RoomModel, _ drawing: TimelineDrawing) -> UIViewController {
        let number = over.number
        let isWanted = { [weak model] in model?.over?.number == number }
        let closed: () -> Void = { [weak model] in model?.closeOver(number) }
        let id = over.message
        let tell: @MainActor (LocalizedText) -> Void = { if isWanted() { Say.sentence($0, in: drawing.texts) } }
        switch over.kind {
        case .text(let text): return TextPage(text, in: drawing.texts, isWanted: isWanted, closed: closed)
        case .entries(let opening):
            let (list, atMs) = (MenuList(opening), over.atMs ?? 0)
            let sheet = MenuSheet(list: list) { [weak self] choice in
                self?.choose(number) {
                    // Not by the list, which a room that begins anew may not have yet: the model says what it cannot do.
                    guard let self else { return }
                    switch choice {
                    case .entry(let entry):
                        if self.model?.saysLost(entry, id, atMs: atMs) != true {
                            drawing.acts.choose(entry, id, atMs: atMs)
                        }
                    case .share(let number): self.share(FilePlace(message: id, number: number))
                    case .quick(let reaction): self.react(reaction, id, atMs)
                    case .picker: self.picker(id, atMs)
                    }
                }
            } close: { [weak self] in
                self?.close(number)
            }
            let next = hosted(sheet, "sheet.menu", drawing, isWanted, closed)
            next.hasCome = { list.seen(tell) }
            return next
        case .picker:
            let sheet = PickerSheet(
                groups: PickerRules.groups.map { ($0.title, model.picks($0.emoji, for: id)) }
            ) { [weak self] reaction in
                self?.close(number) { self?.react(reaction, id, over.atMs ?? 0) }
            } close: { [weak self] in
                self?.close(number)
            }
            return hosted(sheet, "sheet.picker", drawing, isWanted, closed)
        case .reacted(let who):
            let sheet = ReactedSheet(model: who, state: model.state(of: id)) { [weak model] in
                model?.canReact == true
            } tap: { [weak model] in
                model?.tap($0, of: id)
            } card: { [weak self] in
                self?.person(.named($0), id)
            } close: { [weak self] in
                self?.close(number)
            }
            let next = hosted(sheet, "sheet.reacted", drawing, isWanted, closed)
            next.hasCome = { [weak who] in who?.seen(tell) }
            return next
        case .delete:
            let words = QuestionAlert.Words(
                title: L10n.room_timeline_delete_title, text: L10n.room_timeline_delete_body,
                yes: L10n.room_timeline_delete_confirm, no: L10n.room_timeline_cancel)
            return question(over, words, drawing) { [weak model] in
                drawing.acts.deletes(id)
                model?.confirmDelete(number)
            }
        case .edit(let asked):
            let words = QuestionAlert.Words(title: asked.title, text: asked.text, yes: asked.yes, no: asked.no)
            return question(over, words, drawing) { [weak model] in
                if asked.kind == .delete { drawing.acts.deletes(id) }
                model?.answer(asked.id, yes: true)
            }
        }
    }

    private func hosted(
        _ view: some View, _ id: String, _ drawing: TimelineDrawing, _ isWanted: @escaping () -> Bool,
        _ closed: @escaping () -> Void
    ) -> HostedPage {
        HostedPage(
            view.environment(\.texts, drawing.texts).environment(\.avatars, drawing.avatars)
                .environment(\.emoji, drawing.emoji), id: id,
            isWanted: isWanted, closed: closed)
    }

    /// Once: a second tap finds the number gone.
    private func close(_ number: Int, now: () -> Void = {}) {
        guard let model, model.over?.number == number else { return }
        now()
        model.closeOver(number)
        follow()
    }

    private func choose(_ number: Int, _ act: @escaping () -> Void) { close(number) { chosen = act } }

    private func question(
        _ over: OverRoom, _ words: QuestionAlert.Words, _ drawing: TimelineDrawing, agreed: @escaping () -> Void
    ) -> UIAlertController {
        let number = over.number
        let question = QuestionAlert(words, in: drawing.texts) { [weak self] in
            if self?.model?.over?.number == number { agreed() }
        } no: { [weak self] in
            self?.model?.closeOver(number)
        }
        self.question = question
        return question.page
    }
}

extension RoomOver: CustomReflectable {
    /// `dump` would print a message's id.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
