import Foundation
import RustketCore

/// What VoiceOver is told and where it is sent, decided here for the views. Nothing of it is ever
/// logged: an address may carry a password.
public enum SpokenRules {
    /// The screens that `RootView` swaps. A change from one to another is a new screen, a change
    /// within `workspace` is not.
    public enum Place: Hashable, Sendable { case starting, startFailed, terms, addServer, workspace }

    public static func place(_ screen: Screen) -> Place {
        switch screen {
        case .starting: return .starting
        case .startFailed: return .startFailed
        case .terms: return .terms
        case .addServer: return .addServer
        case .restoring, .waitingForSecrets, .login, .home, .failed: return .workspace
        }
    }

    /// The heading of a screen, and what VoiceOver lands on. `workspace`: the shown workspace's
    /// name. Nil when the heading is that name and it is not known or blank.
    public static func title(_ screen: Screen, workspace: String?) -> TextLabel? {
        switch screen {
        case .starting: return .localized(text: L10n.mobile_app_starting)
        case .startFailed(let sentence): return .localized(text: sentence)
        case .terms: return .localized(text: L10n.legal_terms_title)
        case .addServer: return .localized(text: L10n.add_server_title)
        case .restoring, .waitingForSecrets, .login, .home, .failed:
            guard let workspace, said(workspace) != nil else { return nil }
            return .verbatim(text: workspace)
        }
    }

    /// `what` of the thing called `name`, whose name stands beside it on screen.
    public static func about(_ name: String, _ what: String) -> String { "\(name): \(what)" }

    /// A sentence as it is announced: trimmed; nil when nothing is left.
    public static func said(_ text: String) -> String? {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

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
