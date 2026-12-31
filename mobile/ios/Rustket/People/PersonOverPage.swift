import RustketCore
import RustketKit
import SwiftUI
import UIKit

/// What the sheets about people and the pages below them know of each other.
@MainActor
@Observable
final class PersonStop {
    /// Brings VoiceOver to where the last card or report was opened from.
    @ObservationIgnored var back: @MainActor () -> Void = {}
    /// The app is in front: the time on a card moves on.
    var isActive = true
}

/// Shows the card of a person and the sheet of a report over whatever page of the account is on top.
struct PersonOverPage: View {
    let app: AppModel
    let account: AccountModel
    let stop: PersonStop

    @Environment(\.texts) private var texts
    @Environment(\.avatars) private var avatars
    @Environment(\.scenePhase) private var phase

    var body: some View {
        let people = account.people
        PersonHolder(
            app: app, people: people, stop: stop, texts: texts, avatars: avatars, number: people.over?.number,
            question: people.card?.question?.number
        )
        .accessibilityHidden(true)
        .allowsHitTesting(false)
        .onChange(of: phase, initial: true) { stop.isActive = $1 == .active }
    }
}

private struct PersonHolder: UIViewControllerRepresentable {
    let app: AppModel
    let people: People
    let stop: PersonStop
    let texts: Texts
    let avatars: AvatarSource?
    /// Only what changes these two brings another sheet or question.
    let number: Int?
    let question: Int?

    func makeCoordinator() -> PeopleOver { PeopleOver(app, people, stop) }

    func makeUIViewController(context: Context) -> UIViewController {
        let page = UIViewController()
        page.view.isUserInteractionEnabled = false
        context.coordinator.page = page
        return page
    }

    func updateUIViewController(_ page: UIViewController, context: Context) {
        let over = context.coordinator
        (over.texts, over.avatars) = (texts, avatars)
        // Not within an update of SwiftUI's.
        Task { over.follow() }
    }

    static func dismantleUIViewController(_ page: UIViewController, coordinator: PeopleOver) { coordinator.goes() }
}

/// Presents what `People.over` says: one sheet at a time, the next one once whatever lay over the page has left it. A
/// sheet that is asked for while another one leaves would get lost.
@MainActor
final class PeopleOver {
    private static let pause = Duration.milliseconds(100)
    /// So long nothing may be there before it counts as gone: a button of an alert answers a moment after that has left.
    private static let mostMissed = Duration.milliseconds(300)

    private struct Asked {
        let number: Int
        let card: CardModel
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
    var avatars: AvatarSource?

    private weak var app: AppModel?
    private let people: People
    private let stop: PersonStop
    private var shown: Shown?
    private var asked: Asked?
    private var watch: Task<Void, Never>?
    private var hasGone = false

    init(_ app: AppModel, _ people: People, _ stop: PersonStop) {
        (self.app, self.people, self.stop) = (app, people, stop)
    }

    func follow() {
        guard !hasGone, let page else { return }
        if var now = shown {
            let isWanted = people.over?.number == now.number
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
                if let missed, missed.duration(to: .now) >= Self.mostMissed { now.page.show(over: page) }
                return
            }
            shown = nil
            endQuestion()
            // It closes no report that is on its way: that one comes again.
            people.dismiss(now.number)
        }
        guard let over = people.over else { return ended() }
        look()
        guard !page.isPresentedOver, page.viewIfLoaded?.window != nil, let next = made(over) else { return }
        shown = Shown(number: over.number, page: next)
        next.show(over: page)
    }

    /// Nothing about a person is there any more.
    private func ended() {
        watch?.cancel()
        watch = nil
        let back = stop.back
        stop.back = {}
        // The question about a link may have taken it away.
        if page?.isPresentedOver == false { back() }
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

    /// The account's page goes for good.
    func goes() {
        hasGone = true
        watch?.cancel()
        endQuestion()
        if let shown { RoomOver.leave(shown.page, keepsAsking: true) }
        shown = nil
    }

    // The question of a card

    private func ask(over sheet: HostedPage) {
        if var now = asked {
            let page = now.alert.page
            let isWanted = people.card?.question?.number == now.number
            if page.presentingViewController != nil {
                now.isMissed = nil
                asked = now
                if !isWanted { RoomOver.leave(page) }
                return
            }
            let missed = now.isMissed ?? .now
            now.isMissed = missed
            asked = now
            guard !isWanted || missed.duration(to: .now) >= Self.mostMissed else { return }
            endQuestion()
            // It has left without an answer.
            now.card.answer(now.number, yes: false)
        }
        guard let card = people.card, let question = card.question, let texts, sheet.presentedViewController == nil,
            sheet.viewIfLoaded?.window != nil, !sheet.isBeingPresented, !sheet.isBeingDismissed
        else { return }
        let number = question.number
        let words = QuestionAlert.Words(
            text: question.text, yes: question.offer.label, no: L10n.room_panel_cancel,
            isDestructive: question.offer.isDestructive)
        let alert = QuestionAlert(words, in: texts) { [weak card] in
            card?.answer(number, yes: true)
        } no: { [weak card] in
            card?.answer(number, yes: false)
        }
        asked = Asked(number: number, card: card, alert: alert)
        sheet.present(alert.page, animated: true)
    }

    private func endQuestion() {
        asked?.alert.goes()
        asked = nil
    }

    // The sheets

    private func made(_ over: PersonOver) -> HostedPage? {
        guard let app, let texts else { return nil }
        let number = over.number
        let isWanted = { [weak people] in people?.over?.number == number }
        let closed: () -> Void = { [weak people] in people?.dismiss(number) }
        let close: () -> Void = { [weak self] in
            self?.people.dismiss(number)
            self?.follow()
        }
        switch over {
        case .card(let card):
            let next = HostedPage(
                CardSheet(card: card, app: app, close: close).environment(\.texts, texts)
                    .environment(\.avatars, avatars).environment(stop),
                id: "card.sheet", isWanted: isWanted, closed: closed)
            next.hasCome = { [weak card] in
                card?.seen { labels in
                    if isWanted() { Say.words(labels.map(texts.resolve).joined(separator: ", "), in: texts) }
                }
            }
            return next
        case .report(let report):
            let next = HostedPage(
                ReportSheet(report: report, close: close).environment(\.texts, texts), id: "report.sheet",
                isWhole: true, isWanted: isWanted, closed: closed)
            next.mayClose = { [weak report] in report?.mayGo != false }
            next.escapes = { [weak report] in
                if report?.isSending == true { Say.sentence(L10n.mobile_report_sending, in: texts) } else { close() }
            }
            next.hasCome = { [weak report] in
                report?.seen { if isWanted() { Say.sentence($0, in: texts) } }
            }
            return next
        }
    }
}

extension PeopleOver: CustomReflectable {
    /// `dump` would print a person.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
