import RustketKit
import SwiftUI
import UIKit

/// What the page about the encryption keys and whatever has opened it know of each other.
@MainActor
@Observable
final class KeysStop {
    /// Brings VoiceOver to where the page was opened from.
    @ObservationIgnored var back: @MainActor () -> Void = {}
}

/// Shows the page about the encryption keys over whatever screen there is, whoever has asked for it.
struct KeysOverPage: UIViewControllerRepresentable, Unprinted {
    let app: AppModel
    let texts: Texts
    let stop: KeysStop
    /// Only what changes this brings another page.
    let number: Int?

    func makeCoordinator() -> KeysOver { KeysOver(app, stop) }

    func makeUIViewController(context: Context) -> UIViewController {
        let page = UIViewController()
        page.view.isUserInteractionEnabled = false
        page.view.accessibilityElementsHidden = true
        context.coordinator.page = page
        return page
    }

    func updateUIViewController(_ page: UIViewController, context: Context) {
        let over = context.coordinator
        over.texts = texts
        // Not within an update of SwiftUI's.
        Task { over.follow() }
    }

    static func dismantleUIViewController(_ page: UIViewController, coordinator: KeysOver) { coordinator.goes() }
}

/// Presents what `AppModel.keysPage` says, as `PeopleOver` does: the next page once whatever lay over the screen has left
/// it. One that is asked for while another one leaves would get lost.
@MainActor
final class KeysOver {
    private static let pause = Duration.milliseconds(100)
    /// So long nothing may be there before the page counts as refused by the system.
    private static let mostMissed = Duration.milliseconds(300)

    private struct Asked {
        let number: Int
        let model: SaveModel
        let alert: QuestionAlert
        var isMissed: ContinuousClock.Instant?
    }

    private struct Shown {
        let number: Int
        let page: HostedPage
        var hasCome = false
        var isMissed: ContinuousClock.Instant?
    }

    weak var page: UIViewController?
    var texts: Texts?

    private weak var app: AppModel?
    private let stop: KeysStop
    private var shown: Shown?
    private var asked: Asked?
    private var watch: Task<Void, Never>?
    private var hasGone = false

    init(_ app: AppModel, _ stop: KeysStop) { (self.app, self.stop) = (app, stop) }

    func follow() {
        guard !hasGone, let page, let app else { return }
        if var now = shown {
            let isWanted = app.keysNumber == now.number
            if now.page.isShown {
                now.hasCome = true
                now.isMissed = nil
                shown = now
                if isWanted { ask(over: now.page) } else { RoomOver.leave(now.page) }
                return
            }
            if !now.hasCome, isWanted {
                // The system holds it back, or has refused it.
                let missed = page.isPresentedOver ? nil : now.isMissed ?? .now
                now.isMissed = missed
                shown = now
                if let missed, missed.duration(to: .now) >= Self.mostMissed { show(now.page, over: page) }
                return
            }
            shown = nil
            endQuestion()
            app.closeKeys(now.number)
        }
        guard let number = app.keysNumber else { return ended() }
        look()
        guard !page.isPresentedOver, page.viewIfLoaded?.window != nil, let next = made(number) else { return }
        shown = Shown(number: number, page: next)
        show(next, over: page)
    }

    private func show(_ next: HostedPage, over page: UIViewController) {
        // UIKit leaves a search or a message under such a page its keyboard, which would lie over the page.
        if next.modalPresentationStyle == .overFullScreen { page.view.window?.endEditing(true) }
        next.show(over: page)
    }

    private func ended() {
        guard watch != nil else { return }
        watch?.cancel()
        watch = nil
        let back = stop.back
        stop.back = {}
        // Something else may lie there by now.
        if page?.isPresentedOver == false, app?.isRoomCovered == false { back() }
    }

    /// Nobody tells of everything that comes and goes over a page.
    private func look() {
        guard watch == nil else { return }
        watch = Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: Self.pause) } catch { return }
                self?.follow()
            }
        }
    }

    func goes() {
        hasGone = true
        watch?.cancel()
        endQuestion()
        if let shown { RoomOver.leave(shown.page, keepsAsking: true) }
        shown = nil
    }

    /// "Have you saved it?" An alert of SwiftUI would take its yes at once, and that can lie where the button is that has
    /// asked. Never while the page is on its way: taken away in that moment, the alert would end the app.
    private func ask(over sheet: HostedPage) {
        if var now = asked {
            let page = now.alert.page
            let isWanted = now.model.asks == now.number
            if page.presentingViewController != nil {
                now.isMissed = nil
                asked = now
                if !isWanted { RoomOver.leave(page) }
                return
            }
            // A button answers a moment after the alert has left.
            let missed = now.isMissed ?? .now
            now.isMissed = missed
            asked = now
            guard !isWanted || missed.duration(to: .now) >= Self.mostMissed else { return }
            endQuestion()
            now.model.answer(now.number, yes: false)
        }
        guard let model = app?.saving, let number = model.asks, let texts, sheet.presentedViewController == nil,
            sheet.viewIfLoaded?.window != nil, !sheet.isBeingPresented, !sheet.isBeingDismissed
        else { return }
        let words = QuestionAlert.Words(
            title: L10n.e2e_save_password_title, text: L10n.mobile_e2e_saved_confirm_body, yes: L10n.e2e_i_saved,
            no: L10n.e2e_cancel, isDestructive: false)
        let alert = QuestionAlert(words, in: texts) { [weak model] in
            model?.answer(number, yes: true)
        } no: { [weak model] in
            model?.answer(number, yes: false)
        }
        asked = Asked(number: number, model: model, alert: alert)
        sheet.present(alert.page, animated: true)
    }

    private func endQuestion() {
        asked?.alert.goes()
        asked = nil
    }

    private func made(_ number: Int) -> HostedPage? {
        guard let texts, let app else { return nil }
        let close: () -> Void = { [weak self] in
            // What was typed or shown goes before the page does.
            self?.app?.closeKeys(number)
            self?.follow()
        }
        let isWanted = { [weak app] in app?.keysNumber == number }
        let closed: () -> Void = { [weak app] in app?.closeKeys(number) }
        let next: HostedPage
        if let model = app.unlocking {
            next = HostedPage(
                UnlockSheet(model: model, close: close).environment(\.texts, texts), id: "unlock.sheet", isWhole: true,
                isWanted: isWanted, closed: closed)
            next.mayClose = { [weak model] in model?.mayGo != false }
            next.escapes = close
        } else if let model = app.saving {
            let isInMemory = { [weak app] in app?.showsSecretsInMemory == true }
            next = HostedPage(
                SaveSheet(model: model, isInMemory: isInMemory, close: close).environment(\.texts, texts),
                id: "save.sheet", isWhole: true, coversScreen: true, isWanted: isWanted, closed: closed)
            next.escapes = { if model.mayClose { close() } }
        } else {
            return nil
        }
        return next
    }
}

extension KeysOver: CustomReflectable {
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
