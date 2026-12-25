import RustketCore

/// The part of the sign-in screen under its head.
public enum LoginPanel: Hashable, Sendable { case form, code, browser, confirmation }

/// Where the error of a sign-in stands: above the button of the panel on screen, `top` without one.
public enum LoginErrorAt: Hashable, Sendable { case top, form, code, browser, confirmation }

public enum LoginRules {
    @MainActor
    public static func panel(_ login: LoginScreen, _ model: LoginModel) -> LoginPanel {
        panel(login, hidesBrowser: model.hidesBrowser)
    }

    /// `hidesBrowser`: the form stays although a browser sign-in is pending.
    static func panel(_ login: LoginScreen, hidesBrowser: Bool) -> LoginPanel {
        if login.confirmation != nil { return .confirmation }
        if login.twoFactor != nil { return .code }
        return login.browser != nil && !hidesBrowser ? .browser : .form
    }

    /// No second call: while one runs, from the tap on a service until its window is gone, and while the
    /// link it gave back is looked at. Cancelling always works; the confirmation looks at `inFlight` only.
    @MainActor
    public static func locked(_ login: LoginScreen, _ model: LoginModel) -> Bool {
        login.busy || model.isLocked
    }

    @MainActor
    public static func errorAt(_ login: LoginScreen, _ model: LoginModel) -> LoginErrorAt {
        errorAt(login, hidesBrowser: model.hidesBrowser)
    }

    static func errorAt(_ login: LoginScreen, hidesBrowser: Bool) -> LoginErrorAt {
        switch panel(login, hidesBrowser: hidesBrowser) {
        case .confirmation: return .confirmation
        case .code: return .code
        case .browser: return .browser
        case .form: return login.options?.form == true ? .form : .top
        }
    }

    /// What went with the session that the server ended, in numbers; nil: nothing. The drafts are those that the core
    /// knew: this app keeps none of them for the next sign-in.
    public static func lost(_ lost: LostUnsent?) -> LocalizedText? {
        guard let lost else { return nil }
        let messages = L10n.mobile_login_lost_messages(count: Int64(lost.messages))
        let drafts = L10n.mobile_login_lost_drafts(count: Int64(lost.drafts))
        switch (lost.messages > 0, lost.drafts > 0) {
        case (true, true): return L10n.mobile_login_lost_both(drafts: drafts, messages: messages)
        case (true, false): return L10n.mobile_login_lost(what: messages)
        case (false, true): return L10n.mobile_login_lost(what: drafts)
        case (false, false): return nil
        }
    }

    /// Whether the server refused what the panel's field held, so that the field has the error too.
    public static func refusesField(_ at: LoginErrorAt, _ error: LocalizedText?) -> Bool {
        switch at {
        case .top, .browser, .confirmation: return false
        case .form: return error?.key == "errors.unauthorized"
        case .code: return error?.key == "errors.two_factor_invalid"
        }
    }

    /// A mailed code has digits only; an app's prompt also takes the backup codes, which have letters.
    public static func digitsOnly(_ method: TwoFactorMethod) -> Bool { method == .email }
}

public enum RestoreRules {
    /// How long the restoring screen stands before it offers to sign out: a restore takes
    /// milliseconds, and a sign-out during it revokes nothing, since the token is not known yet.
    public static let logoutAfter = Duration.seconds(3)
}
