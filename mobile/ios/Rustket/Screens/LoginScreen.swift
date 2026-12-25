import RustketCore
import RustketKit
import SwiftUI

/// The sign-in of one workspace: the form with the server's other ways in, the code it asks for after
/// it, or what a sign-in in the browser still needs.
struct LoginScreen: View {
    let title: TextLabel?
    let app: AppModel
    let account: AccountModel

    @Environment(\.texts) private var texts
    /// Here, not in the form: it is still there after a cancelled code.
    @State private var user = ""
    /// Where VoiceOver is sent.
    @AccessibilityFocusState private var stop: LoginStop?
    /// The reason, and what went with the session, go with the title only until VoiceOver is sent there once more.
    @State private var saysReason = true

    private var model: LoginModel { account.login }

    /// Why the server signed the account out.
    private var reason: LocalizedText? {
        if case .signedOut(let reason) = account.state.phase { reason?.text() } else { nil }
    }

    /// What went with the session that the server ended.
    private var lost: LocalizedText? {
        guard case .signedOut = account.state.phase else { return nil }
        return LoginRules.lost(account.state.login?.lost)
    }

    var body: some View {
        ScrollViewReader { scroll in
            ScreenColumn(background: Color(.systemGroupedBackground)) {
                head
                if let login = account.state.login {
                    if LoginRules.errorAt(login, model) == .top, let error = model.error {
                        LoginError(sentence: error, stop: $stop)
                            .accessibilityIdentifier("login.error")
                    }
                    panel(login, scroll)
                }
            }
            .scrollDismissesKeyboard(.interactively)
            .onChange(of: account.state.login.map { LoginSeen($0, model) }) { old, new in
                if let old, let new, let next = SpokenRules.next(from: old, to: new) { follow(next, scroll) }
            }
        }
    }

    private var notices: [(id: String, words: String)] {
        [("login.notice", reason), ("login.lost", lost)].compactMap { id, text in
            text.map { (id, texts.resolve($0)) }
        }
    }

    private var head: some View {
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 8) {
                WorkspaceHead(app: app) {
                    ScreenTitle(title: title)
                        // VoiceOver lands here: it is heard without looking for its line.
                        .accessibilityValue(
                            Text(verbatim: saysReason ? notices.map(\.words).joined(separator: "\n") : String())
                        )
                        .accessibilityIdentifier("login.title")
                        .accessibilityFocused($stop, equals: .title)
                }
                AddressText(address: account.info.url)
                    .foregroundStyle(Color(.secondaryText))
                    .accessibilityIdentifier("login.address")
            }
            .id(LoginPart.stop(.title))
            if !notices.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(notices, id: \.id) { notice in
                        SymbolLine(symbol: "info.circle.fill", text: notice.words, color: .primary)
                            .accessibilityElement(children: .combine)
                            .accessibilityIdentifier(notice.id)
                    }
                }
            }
            if app.lifecycle.secretsInMemory { SecretsInMemoryLine() }
        }
    }

    /// The core's record has the name of this view.
    @ViewBuilder
    private func panel(_ login: RustketCore.LoginScreen, _ scroll: ScrollViewProxy) -> some View {
        let locked = LoginRules.locked(login, model)
        switch LoginRules.panel(login, model) {
        case .confirmation:
            if let confirmation = login.confirmation {
                ConfirmPanel(confirmation: confirmation, server: account.info.url, app: app, model: model, stop: $stop)
            }
        case .browser:
            if let completion = login.browser {
                BrowserPanel(completion: completion, model: model, leave: app.leave, locked: locked, stop: $stop)
            }
        case .code:
            if let prompt = login.twoFactor {
                CodePanel(
                    prompt: prompt, model: model, leave: app.leave, locked: locked, stop: $stop, scroll: scroll
                )
                // Another round is another field: nothing typed for the last one is left in it.
                .id(model.round)
            }
        case .form:
            VStack(alignment: .leading, spacing: 24) {
                if let error = login.optionsError {
                    OptionsFailure(error: error, model: model, leave: app.leave, locked: locked)
                        .id(LoginPart.options)
                }
                if let options = login.options {
                    if options.form {
                        PasswordForm(
                            ldap: options.ldap, model: model, leave: app.leave, locked: locked, user: $user,
                            stop: $stop, scroll: scroll)
                    }
                    BrowserButtons(
                        services: options.services, afterForm: options.form, model: model, leave: app.leave,
                        locked: locked)
                } else if login.optionsError == nil {
                    BusyLine(sentence: L10n.mobile_login_options_loading)
                        .accessibilityElement(children: .combine)
                        .accessibilityIdentifier("login.loading")
                }
            }
        }
    }

    // After a change

    private func follow(_ next: LoginNext, _ scroll: ScrollViewProxy) {
        switch next {
        case .go(let place):
            if place == .title { saysReason = false }
            // The place may only appear with this change.
            Task { stop = place }
            // Also for the eye, where it does not all fit.
            withAnimation { scroll.scrollTo(LoginPart.stop(place), anchor: place == .error ? nil : .top) }
        case .say(let sentence):
            Say.sentence(sentence, in: texts)
            withAnimation { scroll.scrollTo(LoginPart.options) }
        }
    }
}

/// What is scrolled to.
enum LoginPart: Hashable {
    case stop(LoginStop)
    case options
    /// The fields with what stands under them, down to the button.
    case form, lastField
    case user, secret
}

private enum LoginField: Hashable { case user, secret }

/// Why the last try failed, above the button that tries again.
struct LoginError: View {
    let sentence: LocalizedText
    let stop: AccessibilityFocusState<LoginStop?>.Binding

    var body: some View {
        ErrorLine(sentence: sentence)
            .accessibilityElement(children: .combine)
            .accessibilityFocused(stop, equals: .error)
            .id(LoginPart.stop(.error))
    }
}

/// The server's ways to sign in could not be loaded; what an earlier try brought stands under it.
private struct OptionsFailure: View {
    let error: ErrorInfo
    let model: LoginModel
    let leave: LeaveGuard
    let locked: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            ErrorLine(sentence: L10n.mobile_login_options_failed(error: Sentences.text(error)))
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("login.options")
            SecondaryButton(
                label: L10n.login_retry, busyLabel: L10n.mobile_login_options_loading, busy: model.reloading,
                enabled: !locked
            ) {
                guard leave.ask == nil else { return }
                Task { await model.reloadOptions() }
            }
            .accessibilityIdentifier("login.retry")
        }
    }
}

/// User name and password. The password is only here, and gone from here once it is sent.
private struct PasswordForm: View {
    let ldap: Bool
    let model: LoginModel
    let leave: LeaveGuard
    let locked: Bool
    @Binding var user: String
    let stop: AccessibilityFocusState<LoginStop?>.Binding
    let scroll: ScrollViewProxy

    @Environment(\.texts) private var texts
    @State private var password = ""
    /// From the tap until the call has returned: the field is empty before the model says it is busy.
    @State private var sending = false
    @FocusState private var typing: LoginField?

    private var busy: Bool { locked || sending }
    private var complete: Bool { !user.allSatisfy(\.isWhitespace) && !password.isEmpty }

    var body: some View {
        let label = ldap ? L10n.login_ldap_user : L10n.login_user
        VStack(alignment: .leading, spacing: 12) {
            FieldRow(name: label) {
                typing = .user
            } field: {
                TextField(text: $user, prompt: Text(verbatim: String())) { Text(verbatim: texts.resolve(label)) }
                    .keyboardType(.emailAddress)
                    .textContentType(.username)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .submitLabel(.next)
                    .focused($typing, equals: .user)
                    .onSubmit { typing = .secret }
                    .accessibilityLabel(Text(verbatim: texts.resolve(label)))
            }
            .disabled(busy)
            .accessibilityIdentifier("login.user")
            .part(LoginPart.user)
            VStack(alignment: .leading, spacing: 12) {
                PasswordField(
                    password: $password, refused: LoginRules.refusesField(.form, model.error) ? model.error : nil,
                    typing: $typing
                ) {
                    send(byReturnKey: true)
                }
                .disabled(busy)
                .accessibilityIdentifier("login.password")
                .part(LoginPart.secret)
                if let error = model.error {
                    LoginError(sentence: error, stop: stop)
                        .accessibilityIdentifier("login.error")
                }
                SubmitButton(
                    label: L10n.login_sign_in, busyLabel: L10n.mobile_login_signing_in,
                    // The options' reload and a sign-in in the browser lock it too, but not from here.
                    busy: busy && !model.reloading && model.choice == nil, enabled: complete && !busy
                ) {
                    send(byReturnKey: false)
                }
                .accessibilityIdentifier("login.submit")
                .padding(.top, 4)
            }
            // Room between the button and the keyboard.
            .padding(.bottom, 12)
            .part(LoginPart.lastField)
        }
        .part(LoginPart.form)
        .modifier(AboveKeyboard(typing: typing, scroll: scroll))
        .onChange(of: model.choice) {
            guard model.choice != nil else { return }
            typing = nil
            // With a password in it iOS may ask whether to save it when the form goes, over what follows.
            password = ""
        }
        .onChange(of: leave.ask == nil) { if leave.ask != nil { typing = nil } }
    }

    private func send(byReturnKey: Bool) {
        guard complete, !busy, leave.ask == nil else { return }
        typing = nil
        sending = true
        let (name, secret) = (user, password)
        password = ""
        Task {
            await model.signIn(user: name, password: secret)
            sending = false
        }
        // The button that says so is under the finger only when it was tapped.
        if byReturnKey { Say.sentence(L10n.mobile_login_signing_in, in: texts) }
    }
}

/// The second step: a code from an app or a mail, or the password again.
private struct CodePanel: View {
    let prompt: TwoFactorPrompt
    let model: LoginModel
    let leave: LeaveGuard
    let locked: Bool
    let stop: AccessibilityFocusState<LoginStop?>.Binding
    let scroll: ScrollViewProxy

    @Environment(\.texts) private var texts
    /// Or the password; gone from here once it is sent.
    @State private var code = ""
    @State private var now = Date.now
    /// From the tap until the call has returned: the field is empty before the model says it is busy.
    @State private var sending = false
    @FocusState private var typing: LoginField?

    private var isPassword: Bool { prompt.method == .password }
    private var busy: Bool { locked || sending }
    private var complete: Bool { isPassword ? !code.isEmpty : !code.allSatisfy(\.isWhitespace) }
    private var refused: LocalizedText? { LoginRules.refusesField(.code, model.error) ? model.error : nil }

    private var lines: CodeLines {
        LoginText.codeLines(prompt, spent: model.codeIsSpent, now: now) { RoomFormats(texts.language).time($0) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 24) {
            VStack(alignment: .leading, spacing: 8) {
                Text(verbatim: texts.resolve(L10n.login_tfa_title))
                    .font(.title2.bold())
                    .accessibilityAddTraits(.isHeader)
                    .accessibilityIdentifier("code.title")
                    .accessibilityFocused(stop, equals: .heading)
                if let help = lines.help {
                    Text(verbatim: texts.resolve(help))
                        .accessibilityIdentifier("code.help")
                }
                if let expiry = lines.expiry {
                    Text(verbatim: texts.resolve(expiry))
                        .font(.subheadline)
                        .foregroundStyle(Color(.secondaryText))
                        .accessibilityIdentifier("code.expiry")
                }
            }
            .id(LoginPart.stop(.heading))
            VStack(alignment: .leading, spacing: 0) {
                VStack(alignment: .leading, spacing: 12) {
                    field
                        .disabled(busy)
                        .accessibilityIdentifier("code.field")
                        .part(LoginPart.secret)
                    if let error = model.error {
                        LoginError(sentence: error, stop: stop)
                            .accessibilityIdentifier("code.error")
                    }
                    SubmitButton(
                        label: L10n.login_tfa_verify, busyLabel: L10n.mobile_login_checking_code, busy: busy,
                        enabled: complete
                    ) {
                        send(byReturnKey: false)
                    }
                    .accessibilityIdentifier("code.submit")
                    .padding(.top, 4)
                }
                // Room between the button and the keyboard, or the next button.
                .padding(.bottom, 12)
                .part(LoginPart.lastField)
                VStack(spacing: 12) {
                    if prompt.method == .email {
                        SecondaryButton(
                            label: L10n.login_tfa_resend, busyLabel: L10n.mobile_profile_code_sending,
                            busy: model.resending
                        ) {
                            guard leave.ask == nil else { return }
                            Task { await model.resendCode() }
                        }
                        .accessibilityIdentifier("code.resend")
                    }
                    SecondaryButton(label: L10n.login_cancel) { model.cancel() }
                        .accessibilityIdentifier("code.cancel")
                }
            }
        }
        .modifier(AboveKeyboard(typing: typing, whole: .lastField, scroll: scroll))
        .onChange(of: leave.ask == nil) { if leave.ask != nil { typing = nil } }
        .task(id: prompt.expiresAtMs) { await watchExpiry() }
    }

    @ViewBuilder
    private var field: some View {
        if isPassword {
            PasswordField(password: $code, refused: refused, typing: $typing) { send(byReturnKey: true) }
        } else {
            let hint = code.isEmpty ? refused.map(texts.resolve) : nil
            FieldRow(name: L10n.login_tfa_code) {
                typing = .secret
            } field: {
                TextField(text: $code, prompt: Text(verbatim: String())) {
                    Text(verbatim: texts.resolve(L10n.login_tfa_code))
                }
                .keyboardType(LoginRules.digitsOnly(prompt.method) ? .asciiCapableNumberPad : .asciiCapable)
                .textContentType(.oneTimeCode)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .submitLabel(.go)
                .focused($typing, equals: .secret)
                .onSubmit { send(byReturnKey: true) }
                .accessibilityLabel(Text(verbatim: texts.resolve(L10n.login_tfa_code)))
                .accessibilityHint(Text(verbatim: hint ?? String()))
            }
        }
    }

    private func send(byReturnKey: Bool) {
        guard complete, !busy, leave.ask == nil else { return }
        typing = nil
        sending = true
        let answer = code
        code = ""
        Task {
            await model.submitCode(answer)
            sending = false
        }
        // The button that says so is under the finger only when it was tapped.
        if byReturnKey { Say.sentence(L10n.mobile_login_checking_code, in: texts) }
    }

    /// Turns the line when the time is up, and says so once; not for a code that had expired before.
    private func watchExpiry() async {
        now = .now
        guard let expires = prompt.expiresAtMs, lines.expiry != nil, !LoginText.hasExpired(prompt, now: now) else {
            return
        }
        while !LoginText.hasExpired(prompt, now: now) {
            // In steps: the expiry is a time of the phone's clock, which may be set meanwhile.
            let rest = Double(expires) / 1000 - now.timeIntervalSince1970
            do { try await Task.sleep(for: .seconds(min(max(rest, 0.05), 60))) } catch { return }
            now = .now
        }
        if let expiry = lines.expiry { Say.sentence(expiry, in: texts) }
    }
}

/// `refused`: why the last password was, its hint until something is typed.
private struct PasswordField: View {
    @Binding var password: String
    let refused: LocalizedText?
    let typing: FocusState<LoginField?>.Binding
    let submit: () -> Void

    @Environment(\.texts) private var texts

    var body: some View {
        let hint = password.isEmpty ? refused.map(texts.resolve) : nil
        FieldRow(name: L10n.login_password) {
            typing.wrappedValue = .secret
        } field: {
            SecureField(text: $password, prompt: Text(verbatim: String())) {
                Text(verbatim: texts.resolve(L10n.login_password))
            }
            .textContentType(.password)
            .submitLabel(.go)
            .focused(typing, equals: .secret)
            .onSubmit(submit)
            .accessibilityLabel(Text(verbatim: texts.resolve(L10n.login_password)))
            .accessibilityHint(Text(verbatim: hint ?? String()))
        }
    }
}

/// The system brings only the line of text above the keyboard: this brings as much of the form as
/// there is room for, always with the field that is typed in.
private struct AboveKeyboard: ViewModifier {
    let typing: LoginField?
    var whole = LoginPart.form
    let scroll: ScrollViewProxy

    @Environment(\.dynamicTypeSize) private var textSize
    @Environment(\.verticalSizeClass) private var height

    private var field: LoginPart? {
        switch typing {
        case .user: .user
        case .secret: .secret
        case nil: nil
        }
    }

    private var part: LoginPart? {
        guard let field else { return nil }
        if height == .compact { return field }
        if textSize.isAccessibilitySize { return typing == .user ? field : .lastField }
        return whole
    }

    func body(content: Content) -> some View {
        content.modifier(ScrollToTyped(part: part, field: field, scroll: scroll))
    }
}
