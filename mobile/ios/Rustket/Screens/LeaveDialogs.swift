import RustketCore
import RustketKit
import SwiftUI

/// The questions of `LeaveGuard` over every screen, before a sign-out or a removal.
struct LeaveDialogs: ViewModifier {
    let app: AppModel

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
            .alert(
                Text(verbatim: texts.resolve(L10n.e2e_sign_out_warning_title)), isPresented: shows(.warning),
                presenting: ask
            ) { ask in
                Button(role: .destructive) {
                    app.leave.goOn()
                } label: {
                    Text(verbatim: texts.resolve(anyway(ask.leave)))
                }
                .accessibilityIdentifier("leave.anyway")
                cancel(L10n.e2e_cancel)
            } message: { ask in
                Text(verbatim: [label(ask), texts.resolve(warning(ask.leave))].joined(separator: "\n\n"))
            }
            .alert(
                Text(verbatim: texts.resolve(L10n.app_remove_title)), isPresented: shows(.confirm), presenting: ask
            ) { _ in
                Button(role: .destructive) {
                    app.leave.confirmed()
                } label: {
                    Text(verbatim: texts.resolve(L10n.app_remove_confirm))
                }
                .accessibilityIdentifier("leave.confirm")
                cancel(L10n.app_cancel)
            } message: { ask in
                Text(verbatim: texts.resolve(L10n.app_remove_body(server: label(ask))))
            }
    }

    private func cancel(_ label: LocalizedText) -> some View {
        Button(role: .cancel) {
            app.leave.cancel()
        } label: {
            Text(verbatim: texts.resolve(label))
        }
        .accessibilityIdentifier("leave.cancel")
    }

    /// Only the buttons answer: SwiftUI also writes `false` for the one that leads to the next step.
    private func shows(_ step: LeaveAsk.Step) -> Binding<Bool> {
        Binding(get: { ask?.step == step }, set: { _ in })
    }

    private func label(_ ask: LeaveAsk) -> String {
        app.accounts.first { $0.id == ask.serverId }.map(app.label) ?? String()
    }

    private func warning(_ leave: Leave) -> LocalizedText {
        switch leave {
        case .signOut: L10n.mobile_e2e_sign_out_unsure
        case .remove: L10n.mobile_e2e_remove_unsure
        }
    }

    private func anyway(_ leave: Leave) -> LocalizedText {
        switch leave {
        case .signOut: L10n.e2e_sign_out_anyway
        case .remove: L10n.e2e_remove_anyway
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
