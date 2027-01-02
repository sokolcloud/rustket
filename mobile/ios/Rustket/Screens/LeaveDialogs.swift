import RustketCore
import RustketKit
import SwiftUI
import UIKit

/// The questions of `LeaveGuard` over every screen, before a sign-out or a removal.
struct LeaveDialogs: ViewModifier {
    let app: AppModel
    /// So long after a question has come in sight its yes is a tap that was meant for what has asked it.
    var early = QuestionGate.delay

    @Environment(\.texts) private var texts

    private var ask: LeaveAsk? { app.leave.ask }

    func body(content: Content) -> some View {
        content
            .overlay {
                if let ask, ask.step == .asking {
                    AskingCard(workspace: label(ask)) { app.leave.cancel() }
                        .id(ask.id)
                }
            }
            .modifier(
                LeaveAlert(question: question(.warning), cancel: L10n.e2e_cancel, early: early) {
                    app.leave.goOn()
                } stay: {
                    app.leave.cancel()
                } show: {
                    app.leave.showsPassword()
                }
            )
            .modifier(
                LeaveAlert(question: question(.confirm), cancel: L10n.app_cancel, early: early) {
                    app.leave.confirmed()
                } stay: {
                    app.leave.cancel()
                })
    }

    /// Nil: another step shows, or none.
    private func question(_ step: LeaveAsk.Step) -> LeaveQuestion? {
        guard let ask, ask.step == step else { return nil }
        let workspace = label(ask)
        // The removal's own question names the workspace itself.
        let words = (step == .warning ? [workspace] : []) + ask.sentences(server: workspace).map(texts.resolve)
        let go = step == .confirm ? L10n.app_remove_confirm : anyway(ask.leave)
        return LeaveQuestion(
            title: texts.resolve(ask.title), message: words.joined(separator: "\n\n"), go: texts.resolve(go),
            id: step == .confirm ? "leave.confirm" : "leave.anyway",
            show: ask.showsPassword ? texts.resolve(L10n.e2e_banner_save_password_action) : nil)
    }

    private func label(_ ask: LeaveAsk) -> String {
        app.accounts.first { $0.id == ask.serverId }.map(app.label) ?? String()
    }

    private func anyway(_ leave: Leave) -> LocalizedText {
        switch leave {
        case .signOut: L10n.e2e_sign_out_anyway
        case .remove: L10n.e2e_remove_anyway
        }
    }
}

/// What one alert says, in words that are shown as they are.
private struct LeaveQuestion: Equatable, Unprinted {
    let title: String
    let message: String
    /// The button that goes on, and its identifier.
    let go: String
    let id: String
    /// The button that shows the encryption password instead; nil: there is none.
    var show: String?
}

/// One alert. While it goes away it keeps its words: by then the next question is asked, or none.
private struct LeaveAlert: ViewModifier {
    /// Nil: it is not asked now.
    let question: LeaveQuestion?
    let cancel: LocalizedText
    let early: Duration
    let go: @MainActor () -> Void
    let stay: @MainActor () -> Void
    var show: @MainActor () -> Void = {}

    @Environment(\.texts) private var texts
    @State private var last: LeaveQuestion?
    /// Nil: it cannot be seen yet.
    @State private var seenAt: ContinuousClock.Instant?

    /// The yes deletes what nobody can bring back, and it can lie where the button is that has asked: nobody leaves by
    /// the second of two quick taps. The alert goes with it, as with every tap on one of its buttons.
    private func agreed() {
        let seen = seenAt?.duration(to: RestClock.now()) ?? .zero
        if seen < early { stay() } else { go() }
    }

    func body(content: Content) -> some View {
        let shown = question ?? last
        content
            // Only the buttons answer: SwiftUI also writes `false` for the one that leads to the next step.
            .alert(
                Text(verbatim: shown?.title ?? String()),
                isPresented: Binding(get: { question != nil }, set: { _ in }), presenting: shown
            ) { shown in
                if let words = shown.show {
                    Button(action: show) { Text(verbatim: words) }
                        .accessibilityIdentifier("leave.show")
                }
                Button(role: .destructive, action: agreed) { Text(verbatim: shown.go) }
                    .accessibilityIdentifier(shown.id)
                Button(role: .cancel, action: stay) { Text(verbatim: texts.resolve(cancel)) }
                    .accessibilityIdentifier("leave.cancel")
            } message: {
                Text(verbatim: $0.message)
            }
            .onChange(of: question, initial: true) { _, new in
                if let new { (last, seenAt) = (new, nil) }
            }
            .task(id: question) {
                guard let question else { return }
                await Self.sight(of: question.title)
                if !Task.isCancelled { seenAt = RestClock.now() }
            }
    }

    /// Until the alert with this title has come to rest. On a slow phone that is long after it was asked for. Should a
    /// system show it in another way, the rest begins after 3 s all the same, and then the yes works.
    private static func sight(of title: String) async {
        let end = ContinuousClock.now + .seconds(3)
        while !isInSight(title), ContinuousClock.now < end {
            do { try await Task.sleep(for: .milliseconds(50)) } catch { return }
        }
    }

    private static func isInSight(_ title: String) -> Bool {
        UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .filter { $0.activationState == .foregroundActive }
            .flatMap(\.windows)
            .compactMap(\.rootViewController)
            .flatMap(\.presentedOver)
            .contains { page in
                guard let alert = page as? UIAlertController, alert.title == title else { return false }
                return alert.viewIfLoaded?.window != nil && !alert.isBeingPresented && !alert.isBeingDismissed
            }
    }
}

/// Holds the screen while the core is asked for an unsaved password. That takes milliseconds as a
/// rule: the words come only when it takes longer.
private struct AskingCard: View {
    let workspace: String
    let cancel: () -> Void

    @Environment(\.texts) private var texts
    @State private var shown = false
    @AccessibilityFocusState private var spoken: Bool

    var body: some View {
        ZStack {
            Color.black.opacity(shown ? 0.4 : 0)
                .ignoresSafeArea()
                .contentShape(.rect)
                // Takes every tap from the screen under it.
                .onTapGesture {}
                .accessibilityHidden(true)
            if shown {
                ViewThatFits(in: .vertical) {
                    card
                    ScrollView { card }
                }
                .frame(maxWidth: 360)
                .padding(20)
                .accessibilityElement(children: .contain)
                .accessibilityAddTraits(.isModal)
                .accessibilityAction(.escape, cancel)
            }
        }
        .task {
            do { try await Task.sleep(for: .milliseconds(300)) } catch { return }
            shown = true
            // The card appears only with this change.
            Task { spoken = true }
        }
    }

    private var card: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(verbatim: workspace)
                .font(.headline)
                .accessibilityAddTraits(.isHeader)
                .accessibilityFocused($spoken)
            BusyLine(sentence: L10n.mobile_details_busy)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("leave.asking")
            SecondaryButton(label: L10n.e2e_cancel, action: cancel)
                .accessibilityIdentifier("leave.cancel")
        }
        .padding(20)
        .background(Color(.secondarySystemGroupedBackground), in: .rect(cornerRadius: 20))
    }
}
