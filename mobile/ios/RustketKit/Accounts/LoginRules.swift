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
