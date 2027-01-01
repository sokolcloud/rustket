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
    private var watch: Task<Void, Never>?
    private var hasGone = false

    init(_ app: AppModel, _ stop: KeysStop) { (self.app, self.stop) = (app, stop) }

    func follow() {
        guard !hasGone, let page, let app else { return }
        if var now = shown {
            let isWanted = app.unlocking?.number == now.number
            if now.page.isShown {
                now.hasCome = true
                now.isMissed = nil
                shown = now
                if !isWanted { RoomOver.leave(now.page) }
                return
            }
            if !now.hasCome, isWanted {
                // The system holds it back, or has refused it.
                let missed = page.isPresentedOver ? nil : now.isMissed ?? .now
                now.isMissed = missed
                shown = now
                if let missed, missed.duration(to: .now) >= Self.mostMissed { now.page.show(over: page) }
                return
            }
            shown = nil
            app.closeKeys(now.number)
        }
        guard let model = app.unlocking else { return ended() }
        look()
        guard !page.isPresentedOver, page.viewIfLoaded?.window != nil, let next = made(model) else { return }
        shown = Shown(number: model.number, page: next)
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
        if let shown { RoomOver.leave(shown.page, keepsAsking: true) }
        shown = nil
    }

    private func made(_ model: UnlockModel) -> HostedPage? {
        guard let texts else { return nil }
        let number = model.number
        let close: () -> Void = { [weak self] in
            // What was typed goes before the page does.
            self?.app?.closeKeys(number)
            self?.follow()
        }
        let next = HostedPage(
            UnlockSheet(model: model, close: close).environment(\.texts, texts), id: "unlock.sheet", isWhole: true,
            isWanted: { [weak app] in app?.unlocking?.number == number },
            closed: { [weak app] in app?.closeKeys(number) })
        next.mayClose = { [weak model] in model?.mayGo != false }
        next.escapes = close
        return next
    }
}

extension KeysOver: CustomReflectable {
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
