import Foundation
import RustketCore

/// What VoiceOver is told and where it is sent, decided here for the views. Nothing of it is ever
/// logged: an address may carry a password.
public enum SpokenRules {
    /// The screens that `RootView` swaps, a workspace's by its id. A change from one to another is a
    /// new screen, said once.
    public enum Place: Hashable, Sendable {
        case starting, startFailed, terms, addServer
        case removing(String)
        case restoring(String)
        case waitingForSecrets(String)
        case login(String)
        case home(String)
        case failed(String)
    }

    public static func place(_ screen: Screen) -> Place {
        switch screen {
        case .starting: return .starting
        case .startFailed: return .startFailed
        case .terms: return .terms
        case .addServer: return .addServer
        case .removing(let id): return .removing(id)
        case .restoring(let id): return .restoring(id)
        case .waitingForSecrets(let id): return .waitingForSecrets(id)
        case .login(let id): return .login(id)
        case .home(let id): return .home(id)
        case .failed(let id, _): return .failed(id)
        }
    }

    /// The heading of a screen, and what VoiceOver lands on. `workspace`: the shown workspace's
    /// label, `site`: its server's own name, on the sign-in screen. Nil when the heading needs a name
    /// and none is known or all are blank.
    public static func title(_ screen: Screen, workspace: String?, site: String?) -> TextLabel? {
        let workspace = workspace.flatMap { said($0) == nil ? nil : $0 }
        switch screen {
        case .starting: return .localized(text: L10n.mobile_app_starting)
        case .startFailed(let sentence): return .localized(text: sentence)
        case .terms: return .localized(text: L10n.legal_terms_title)
        case .addServer: return .localized(text: L10n.add_server_title)
        case .restoring: return .localized(text: L10n.mobile_account_restoring)
        case .waitingForSecrets: return .localized(text: L10n.mobile_account_waiting_secrets)
        case .failed(_, let error):
            return .localized(text: L10n.mobile_account_failed(error: Sentences.text(error)))
        case .login:
            let site = site.flatMap { said($0) == nil ? nil : $0 }
            return (site ?? workspace).map { .localized(text: L10n.login_title(site: $0)) }
        case .home, .removing: return workspace.map { .verbatim(text: $0) }
        }
    }

    /// The heading above the rooms, where the bar shows the workspace's name alone.
    public static func rooms(workspace: String?, texts: Texts) -> String {
        RowRules.joined([texts.resolve(L10n.room_composer_ac_rooms), workspace ?? ""])
    }

    /// `what` of the thing called `name`, whose name stands beside it on screen.
    public static func about(_ name: String, _ what: String) -> String { "\(name): \(what)" }

    /// The line of the bar over unread messages: its title, and the words it shows where they are others.
    public static func unreadBar(_ title: String, _ words: String) -> String {
        words == title ? title : RowRules.joined([title, words])
    }

    /// A sentence as it is announced: trimmed; nil when nothing is left.
    public static func said(_ text: String) -> String? {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    /// What a field is for, once something stands in it, also a blank: until then its placeholder is read.
    public static func hint(_ text: String, _ hint: String) -> String? { text.isEmpty ? nil : hint }

    /// The voice a text of this language needs (BCP 47). The app's Chinese is Simplified.
    public static func voice(_ language: TextLanguage) -> String {
        switch language {
        case .en, .ru, .es, .th: return language.rawValue
        case .zh: return "zh-CN"
        }
    }

    /// A place on "Add a workspace" that VoiceOver is sent to.
    public enum Stop: Hashable, Sendable { case field, error, found, duplicate }

    /// One way per event: VoiceOver is sent somewhere, or a sentence is announced, never both.
    public enum Next: Equatable, Sendable {
        case go(Stop)
        case say(LocalizedText)
    }

    /// After a change of the add-server phase; nil: nothing. A view may see a quick answer without
    /// the call before it, so what a call leads to does not ask for `probing` or `adding` in `old`.
    public static func next(from old: AddServerPhase, to new: AddServerPhase) -> Next? {
        switch (old, new) {
        case (.probing, .found(let info, _)), (.edit, .found(let info, _)):
            return .go(info.existingServerId == nil ? .found : .duplicate)
        // "Connect" keeps its place under the finger, so the error is announced.
        case (.probing, .edit(let error?, _)), (.edit, .edit(let error?, _)):
            return .say(error)
        case (.found, .edit(let error, adding: true)):
            return .go(error == nil ? .field : .error)
        case (.probing, .edit(nil, _)), (.found(_, adding: false), .edit(_, adding: false)):
            return .go(.field)
        // Added: the screen goes.
        case (.found(_, adding: true), .edit(_, adding: false)):
            return nil
        case (.edit, .edit(nil, _)), (.edit, .probing), (.probing, .probing), (.found, .probing), (.found, .found):
            return nil
        }
    }

    /// After a change of the terms' state: the sentence of a save that has just failed. `retried`:
    /// "I agree" was tapped since `old`, whose failure is then another one.
    public static func failedSave(from old: TermsState, to new: TermsState, retried: Bool = false) -> LocalizedText? {
        new.failed && (!old.failed || retried) ? L10n.mobile_terms_save_failed : nil
    }
}

/// What the sign-in screen shows, as far as VoiceOver follows it; for `onChange`.
public struct LoginSeen: Equatable, Sendable {
    fileprivate let panel: LoginPanel
    fileprivate let round: Int
    fileprivate let confirmation: UInt64?
    /// The browser window lies over it.
    fileprivate let covered: Bool
    fileprivate let error: LocalizedText?
    fileprivate let tries: Int
    fileprivate let hasOptions: Bool
    fileprivate let optionsError: ErrorInfo?
    fileprivate let optionsTries: Int
    fileprivate let reloading: Bool

    @MainActor
    public init(_ login: LoginScreen, _ model: LoginModel) {
        panel = LoginRules.panel(login, model)
        round = model.round
        confirmation = login.confirmation?.id
        covered = model.isCovered
        error = model.error
        tries = model.tries
        hasOptions = login.options != nil
        optionsError = login.optionsError
        optionsTries = model.optionsTries
        reloading = model.reloading
    }
}

/// A place on the sign-in screen that VoiceOver is sent to.
public enum LoginStop: Hashable, Sendable { case title, heading, error }

/// As `SpokenRules.Next`: sent somewhere, or told something, never both.
public enum LoginNext: Equatable, Sendable {
    case go(LoginStop)
    case say(LocalizedText)
}

extension SpokenRules {
    /// After a change on the sign-in screen; nil: nothing.
    public static func next(from old: LoginSeen, to new: LoginSeen) -> LoginNext? {
        // Said when the window is gone.
        if new.covered { return nil }
        // By the tries, not by the sentence: a second wrong password is read again.
        let failed = new.error != nil && new.tries != old.tries
        let isNew =
            new.panel != old.panel || new.panel == .code && new.round != old.round
            || new.panel == .confirmation && new.confirmation != old.confirmation
        if isNew, new.panel != .form { return .go(.heading) }
        if failed { return .go(.error) }
        // Back at the form, or from under the window at what stood there.
        if isNew || old.covered { return .go(new.panel == .form ? .title : .heading) }
        let reloaded = new.optionsTries != old.optionsTries
        // A load that the core made itself fails once; a reload's error is said when its call has ended.
        let loadFailed = new.panel == .form && old.optionsError == nil && !new.reloading
        if let error = new.optionsError, reloaded || loadFailed {
            return .say(L10n.mobile_login_options_failed(error: Sentences.text(error)))
        }
        return reloaded && new.hasOptions ? .go(.title) : nil
    }
}
