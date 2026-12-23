import RustketCore
import RustketKit
import SwiftUI

/// The ways to sign in on a web page: the server's services in its order, last its web app, which takes
/// any of them. Without the server's colours: nobody has checked that they can be read.
struct BrowserButtons: View {
    let services: [LoginService]
    /// The form for a password stands above.
    let afterForm: Bool
    let model: LoginModel
    let leave: LeaveGuard
    let locked: Bool

    @Environment(\.texts) private var texts

    var body: some View {
        VStack(spacing: 12) {
            if afterForm {
                HStack(spacing: 12) {
                    line
                    Text(verbatim: texts.resolve(L10n.login_or))
                        .foregroundStyle(Color(.secondaryText))
                    line
                }
                .padding(.bottom, 12)
            }
            ForEach(services, id: \.name) { service in
                button(L10n.login_continue_with(service: service.label), .service(service.name), service)
                    .accessibilityIdentifier("login.service.\(service.name)")
            }
            button(L10n.login_browser, .webApp, nil)
                .accessibilityIdentifier("login.browser")
        }
    }

    private var line: some View {
        VStack { Divider() }
    }

    private func button(_ label: LocalizedText, _ choice: BrowserChoice, _ service: LoginService?) -> some View {
        SecondaryButton(label: label, busy: model.choice == choice, enabled: !locked) {
            guard !locked, leave.ask == nil else { return }
            Task { await model.begin(service) }
        }
    }
}

/// A sign-in in the browser that has not come back yet, once its window is closed.
struct BrowserPanel: View {
    let completion: BrowserCompletion
    let model: LoginModel
    let leave: LeaveGuard
    let locked: Bool
    let stop: AccessibilityFocusState<LoginStop?>.Binding

    @Environment(\.texts) private var texts

    var body: some View {
        let offersContinue = LoginText.offersContinue(completion, model.browser)
        VStack(alignment: .leading, spacing: 24) {
            VStack(alignment: .leading, spacing: 8) {
                Text(verbatim: texts.resolve(L10n.mobile_login_pending_title))
                    .font(.title2.bold())
                    .accessibilityAddTraits(.isHeader)
                    .accessibilityIdentifier("browser.title")
                    .accessibilityFocused(stop, equals: .heading)
                if model.returning {
                    BusyLine(sentence: L10n.mobile_login_signing_in)
                        .accessibilityElement(children: .combine)
                        .accessibilityIdentifier("browser.busy")
                } else {
                    let text = offersContinue ? L10n.login_saml_browser_hint : LoginText.pending(completion)
                    Text(verbatim: texts.resolve(text))
                        .accessibilityIdentifier("browser.text")
                }
            }
            .id(LoginPart.stop(.heading))
            VStack(alignment: .leading, spacing: 12) {
                if offersContinue {
                    SubmitButton(
                        label: L10n.login_saml_browser_continue, busy: model.choice == .webApp, enabled: !locked
                    ) {
                        guard !locked, leave.ask == nil else { return }
                        Task { await model.continueFromBrowser() }
                    }
                    .accessibilityIdentifier("browser.continue")
                }
                if let error = model.error {
                    LoginError(sentence: error, stop: stop)
                        .accessibilityIdentifier("browser.error")
                }
                if model.browser != nil {
                    SecondaryButton(label: L10n.login_open_again, enabled: model.canOpenAgain) {
                        guard !locked, leave.ask == nil else { return }
                        model.openAgain()
                    }
                    .accessibilityIdentifier("browser.again")
                }
                SecondaryButton(label: L10n.login_cancel) { model.cancel() }
                    .accessibilityIdentifier("browser.cancel")
            }
        }
    }
}

/// "Sign in as …?" for a link that brings a token: any web page can open one with the token of a
/// stranger. "Sign in" works only once the question could be read (`ConfirmGate`), "Cancel" at once.
struct ConfirmPanel: View {
    let confirmation: AccountConfirmation
    let server: String
    let app: AppModel
    let model: LoginModel
    let stop: AccessibilityFocusState<LoginStop?>.Binding

    @Environment(\.texts) private var texts
    @Environment(\.scenePhase) private var phase
    @State private var gate = ConfirmGate()
    /// When the gate was last looked at for the button; a tap looks again.
    @State private var now = ContinuousClock.now
    /// The answer under way is a yes.
    @State private var accepting = false

    private struct Shown: Hashable {
        let id: UInt64
        let visible: Bool
    }

    /// Nothing lies over the question.
    private var visible: Bool {
        phase == .active && !app.browser.isUp && app.leave.ask == nil && app.warning == nil
    }

    private var answering: Bool { model.inFlight > 0 }

    var body: some View {
        let shown = Shown(id: confirmation.id, visible: visible)
        let lines = LoginText.confirmation(confirmation)
        VStack(alignment: .leading, spacing: 24) {
            VStack(alignment: .leading, spacing: 8) {
                Text(verbatim: texts.resolve(L10n.deeplink_confirm_title))
                    .font(.title2.bold())
                    .accessibilityAddTraits(.isHeader)
                    .accessibilityIdentifier("confirm.title")
                    .accessibilityFocused(stop, equals: .heading)
                Text(verbatim: texts.resolve(L10n.deeplink_confirm_question))
            }
            .id(LoginPart.stop(.heading))
            VStack(alignment: .leading, spacing: 8) {
                Text(verbatim: texts.resolve(lines.user))
                    .accessibilityIdentifier("confirm.user")
                if let name = lines.name {
                    Text(verbatim: texts.resolve(name))
                        .accessibilityIdentifier("confirm.name")
                }
                Text(verbatim: texts.resolve(L10n.mobile_confirm_server(server: server)))
                    .accessibilityIdentifier("confirm.server")
            }
            SymbolLine(
                symbol: "exclamationmark.triangle.fill", text: texts.resolve(L10n.mobile_confirm_warning),
                color: Color(.errorText)
            )
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("confirm.warning")
            VStack(alignment: .leading, spacing: 12) {
                if let error = model.error {
                    LoginError(sentence: error, stop: stop)
                        .accessibilityIdentifier("confirm.error")
                }
                SubmitButton(
                    label: L10n.deeplink_confirm_sign_in, busyLabel: L10n.mobile_login_signing_in,
                    busy: accepting && answering,
                    enabled: !answering && visible && gate.accepts(confirmation.id, at: now)
                ) {
                    guard visible, gate.accepts(confirmation.id, at: .now) else { return }
                    answer(true)
                }
                .accessibilityIdentifier("confirm.accept")
                SecondaryButton(label: L10n.app_cancel, enabled: !answering) { answer(false) }
                    .accessibilityIdentifier("confirm.refuse")
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onEveryTouch { gate.touched(at: .now) }
        .onChange(of: shown, initial: true) {
            if shown.visible { gate.shown(shown.id, at: .now) } else { gate.hidden() }
        }
        .onDisappear { gate.hidden() }
        .task(id: shown) {
            // A touch meanwhile makes the wait longer: look again at its end.
            while shown.visible {
                now = .now
                let wait = gate.wait(shown.id, at: now)
                if wait <= .zero { return }
                do { try await Task.sleep(for: wait) } catch { return }
            }
        }
    }

    private func answer(_ accept: Bool) {
        guard !answering else { return }
        accepting = accept
        Task { await model.confirm(confirmation.id, accept: accept) }
    }
}
