import RustketKit
import SwiftUI
import UIKit

/// Shows the system's pages on which files are chosen, and the sheet with the chosen ones while the model has it open,
/// with the room's page as their owner: one at a time, and nothing while the room is not the page on top. `RoomOver`
/// does the same for what belongs to a message; the model lets only one of the two have something.
@MainActor
final class SendOver {
    private static let pause = Duration.milliseconds(100)
    /// So long the menu of the button may take to go.
    private static let mostWait = Duration.seconds(3)
    /// So often, once in a `pause`, a page of the system is looked for until it is there: it comes from another process,
    /// and 1.8 s were seen on a Mac. Not by the clock, which runs on while the app is away.
    private static let mostLooks = 100
    /// And so often one of "Files" that has gone: what was chosen may come right behind.
    private static let lastLooks = 3

    private weak var page: WritingController?
    private weak var model: RoomModel?
    /// Nothing of a message lies over the page.
    private let isFree: () -> Bool
    private var chooser: FileChooser? { didSet { coverChanged() } }
    /// A way was chosen, and its page is not there yet.
    private var opening: Task<Void, Never>?
    /// The question about the camera's permission.
    private var blocked: UIViewController? { didSet { coverChanged() } }
    /// One of these two was on screen.
    private var hasCome = false
    /// How often it is still looked for while it is not.
    private var looks = 0
    private var shown: SendPage?
    private var watch: Task<Void, Never>?
    /// The field had the keyboard before the button was touched. It gets it back at the end of all that follows.
    private var hadKeyboard = false
    /// Something was shown or asked for, and its end has not been seen to yet.
    private var isBegun = false
    /// The person has come from the button: VoiceOver goes back there.
    private var isFromButton = false

    var drawing: TimelineDrawing?
    /// How a size is written.
    var sizes: RowContext?
    var openSettings: @MainActor () -> Void = {}

    init(_ page: WritingController, _ model: RoomModel, isFree: @escaping () -> Bool) {
        (self.page, self.model, self.isFree) = (page, model, isFree)
    }

    /// Nothing is there, nor on its way.
    var isIdle: Bool { !isBusy && model?.sheet.isOpen != true }
    private var isBusy: Bool { chooser != nil || opening != nil || blocked != nil || shown != nil }

    private func coverChanged() { model?.isUnderSystem = chooser != nil || blocked != nil }

    /// The button's menu comes, before the system may take the keyboard away for it.
    func touched() { if !isBusy { hadKeyboard = page?.field.isFirstResponder == true } }

    func choose(_ way: FileWay) {
        guard !isBusy, let model, model.mayAttach, !isTaken else { return }
        (isBegun, isFromButton) = (true, true)
        model.goesToAttach()
        page?.keepCovered()
        opening = Task { [weak self] in
            // The menu is still there: the system would show nothing over it.
            let end = ContinuousClock.now + Self.mostWait
            while self?.page?.isPresentedOver == true, .now < end, !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(20))
            }
            let mayOpen = way == .camera ? await Self.mayUseCamera() : true
            guard let self, !Task.isCancelled else { return }
            opening = nil
            open(way, mayOpen: mayOpen)
        }
    }

    private static func mayUseCamera() async -> Bool {
        if let isAllowed = FileChooser.camera.isAllowed { return isAllowed }
        return await FileChooser.camera.ask()
    }

    private func open(_ way: FileWay, mayOpen: Bool) {
        guard let page, let model, !isAway, model.mayAttach, !isTaken, !page.isPresentedOver,
            page.view.window != nil
        else { return ends() }
        page.field.closeKeyboard()
        (hasCome, looks) = (false, Self.mostLooks)
        if mayOpen {
            let chooser = FileChooser(way, for: model.sheet)
            chooser.ended = { [weak self] in self?.follow() }
            self.chooser = chooser
            page.present(chooser.page, animated: true)
        } else if let texts = drawing?.texts {
            let alert = UIAlertController(
                title: nil, message: texts.resolve(L10n.mobile_attach_camera_blocked), preferredStyle: .alert)
            alert.addAction(UIAlertAction(title: texts.resolve(L10n.app_close), style: .cancel))
            alert.addAction(
                UIAlertAction(title: texts.resolve(L10n.mobile_push_open_system), style: .default) { [weak self] _ in
                    self?.openSettings()
                })
            blocked = alert
            page.present(alert, animated: true)
        }
        look()
    }

    /// Pictures were pasted into the field.
    func paste(_ pictures: [NSItemProvider]) {
        guard !isBusy, let model, model.mayAttach, !isTaken else { return }
        hadKeyboard = page?.field.isFirstResponder == true
        isFromButton = false
        ChosenFiles.take(pictures, from: .clipboard, into: model.sheet)
        follow()
    }

    /// Something lies over the messages, or the card of a person.
    private var isTaken: Bool { model.map { $0.isCovered || $0.isUnderPerson } ?? true }

    /// The room is not the page on top any more, or goes.
    private var isAway: Bool { model.map { $0.isUnderPage || $0.isLeft || $0.isEnded } ?? true }

    /// Brings what is on screen in line with the model. Asked at each change of the page, and while something is there or
    /// waits: of the end of a page the system tells in more ways than one, and of some not at all.
    func follow() {
        guard let page else { return }
        if let other = chooser?.page ?? blocked {
            let isOver = chooser?.isOver == true
            if other.presentingViewController != nil {
                (hasCome, looks) = (true, other is UIDocumentPickerViewController ? Self.lastLooks : 0)
                if isAway || isOver { RoomOver.leave(other) }
                return look()
            }
            // One that is on its way is not there either.
            if looks > 0, !isOver { return look() }
            letGo()
        }
        let isWanted = model?.sheet.isOpen == true && !isAway
        if let shown {
            if shown.isShown {
                // What was chosen while it leaves gets a sheet of its own.
                if !isWanted || shown.look.isOver {
                    shown.look.isOver = true
                    shown.goes()
                }
                return look()
            }
            self.shown = nil
        }
        guard isWanted, let model else {
            if isBegun, !isBusy { ends() }
            return
        }
        // What of a message was there has to go first, and so has a menu.
        if let texts = drawing?.texts, page.view.window != nil, isFree(), !page.isPresentedOver {
            page.keepCovered()
            page.field.closeKeyboard()
            let next = made(model, texts)
            (shown, isBegun) = (next, true)
            next.show(over: page)
        }
        look()
    }

    private final class PageBox {
        weak var page: SendPage?
    }

    private func made(_ model: RoomModel, _ texts: Texts) -> SendPage {
        let sheet = model.sheet
        let box = PageBox()
        let look = SendLook()
        let next = SendPage(
            SendSheetView(sheet: sheet, look: look, sizes: sizes) { box.page?.isModalInPresentation = $0 }
                .environment(\.texts, texts),
            id: "send.sheet", isWhole: true,
            isWanted: { [weak self] in box.page != nil && self?.shown === box.page },
            closed: {})
        next.look = look
        next.pulledDown = { [weak sheet] in sheet?.close() }
        box.page = next
        return next
    }

    /// All has gone, and the person is on the page again.
    private func ends() {
        defer { (isBegun, hadKeyboard, isFromButton) = (false, false, false) }
        guard let page, !isAway else { return }
        if hadKeyboard {
            page.bringKeyboardBack()
        } else if isFromButton, !page.composer.attachButton.isHidden {
            Say.changed(page.composer.attachButton)
        }
    }

    /// Of a page of the system, wherever it is.
    private func letGo() {
        if let page = chooser?.page ?? blocked, !hasCome || page.presentingViewController != nil {
            Self.leaves(page, chooser)
        }
        (chooser, blocked) = (nil, nil)
    }

    /// Nobody waits for this page any more, and it may still come. Until it has gone its chooser is there: what is chosen
    /// meanwhile finds no sheet, and its copies go.
    private static func leaves(_ page: UIViewController, _ chooser: FileChooser?) {
        Task {
            for _ in 0..<mostLooks where page.presentingViewController == nil { try? await Task.sleep(for: pause) }
            for _ in 0..<mostLooks where page.presentingViewController != nil {
                RoomOver.leave(page)
                try? await Task.sleep(for: pause)
            }
            withExtendedLifetime(chooser) {}
        }
    }

    private func look() {
        guard watch == nil else { return }
        watch = Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: Self.pause) } catch { return }
                guard let self else { return }
                if looks > 0 { looks -= 1 }
                follow()
                // A sheet that waits under another page is asked for when that has gone.
                guard isBusy || model?.sheet.isOpen == true && !isAway else { break }
            }
            self?.watch = nil
        }
    }

    /// The room's page goes for good. What is in the sheet is the model's.
    func goes() {
        watch?.cancel()
        opening?.cancel()
        letGo()
        if let shown {
            shown.look.isOver = true
            RoomOver.leave(shown, keepsAsking: true)
        }
        (shown, opening) = (nil, nil)
    }
}
