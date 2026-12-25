import RustketCore

/// The one place where an error becomes a sentence. The sentences are the core's; what is no
/// `FfiError` (a panic of the core arrives as such an error) reads `mobile.error.internal`. A
/// sentence may carry the server's own words as its `reason`: for the screen, never for a log line.
public enum Sentences {
    public static func text(_ error: any Error) -> LocalizedText {
        (error as? FfiError).map { text($0.info()) } ?? L10n.mobile_error_internal
    }

    public static func text(_ info: ErrorInfo) -> LocalizedText { info.text() }

    /// Of what is done in a room. What the core gives as a reason there is English and says nothing to a person,
    /// and the general sentences of a refusal and of no connection speak of the sign-in.
    static func inRoom(_ info: ErrorInfo) -> LocalizedText {
        switch info.kind {
        case .server: return L10n.mobile_error_server_generic
        case .tls: return L10n.mobile_error_tls
        case .unauthorized: return L10n.mobile_refusal_other
        case .notConnected: return L10n.mobile_invite_not_connected
        default: return text(info)
        }
    }

    /// Why a message was not sent. `send`: the header's now, which can know it better.
    static func notSent(_ info: ErrorInfo, send: SendAvailability) -> LocalizedText {
        switch info.kind {
        case .messageTooLong(let max): return L10n.room_composer_too_long(count: Int64(max))
        case .encryptionRequired:
            switch send {
            case .askUnencrypted: return L10n.mobile_e2e_answer_first
            case .encryptionRequired: return blocked(send) ?? L10n.e2e_composer_unavailable
            default: return L10n.e2e_composer_unavailable
            }
        case .refused(.roomNotWritable): return blocked(send) ?? inRoom(info)
        case .unknownRoom: return L10n.mobile_room_closed_gone
        // Not of a message; their sentences speak of an address or the sign-in.
        case .notSignedIn, .noLoginInProgress, .twoFactorInvalid, .invalidUrl: return L10n.mobile_error_internal
        case .network, .rateLimited: return info.unsentText()
        case .server:
            let sentence = info.unsentText()
            // The general one gives the core's English reason.
            return sentence == text(info) ? inRoom(info) : sentence
        default: return inRoom(info)
        }
    }

    /// Why nobody can write in a room; nil: the reader can.
    private static func blocked(_ send: SendAvailability) -> LocalizedText? {
        switch send {
        case .allowed: return nil
        case .encryptionRequired(let block):
            switch block {
            case .settingsUnknown: return L10n.e2e_composer_settings_unknown
            case .roomUnknown: return L10n.e2e_composer_room_unknown
            case .locked: return L10n.e2e_composer_locked
            case .waitingKeys: return L10n.e2e_composer_waiting
            case .unavailable: return L10n.e2e_composer_unavailable
            }
        case .askUnencrypted(let why, _):
            switch why {
            case .roomOff: return L10n.e2e_ask_room_off
            case .serverOff: return L10n.e2e_ask_server_off
            case .noKey: return L10n.e2e_ask_no_key
            }
        case .notJoined: return L10n.room_composer_block_not_subscribed
        case .archived: return L10n.room_composer_block_archived
        case .muted: return L10n.room_composer_block_muted
        case .readOnly: return L10n.room_composer_block_read_only
        case .youBlocked: return L10n.room_composer_block_you_blocked
        case .blockedByPartner: return L10n.room_composer_block_blocked
        }
    }

    static func inRoom(_ error: any Error) -> LocalizedText {
        (error as? FfiError).map { inRoom($0.info()) } ?? text(error)
    }

    /// False for an error the person caused themselves, such as a call a newer one replaced.
    public static func worthTelling(_ error: any Error) -> Bool {
        (error as? FfiError)?.info().worthTelling() ?? true
    }

    public static func worthTelling(_ info: ErrorInfo) -> Bool { info.worthTelling() }

    /// After a sign-out that threw: nil when it was refused before anything was done, or cancelled;
    /// otherwise the account is signed out here and only the server did not confirm.
    public static func afterSignOut(_ error: any Error) -> LocalizedText? {
        guard let error = error as? FfiError else { return text(error) }
        switch error {
        case .NotSignedIn, .AccountStopped, .Cancelled: return nil
        default: return L10n.app_revoke_failed
        }
    }

    /// The sentence to show, nil when there is nothing to tell.
    public static func told(_ error: any Error) -> LocalizedText? {
        worthTelling(error) ? text(error) : nil
    }
}
