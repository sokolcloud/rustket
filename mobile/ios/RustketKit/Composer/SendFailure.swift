import RustketCore

/// The sentences for a message that did not go out. Those of the sign-in would be nonsense here.
enum SendFailure {
    /// Why `send` or `retrySend` refused, or a row failed. `send`: the header's now, which can know it better.
    /// `isGone`: the core has said that the room is gone. `quoting`: the message quotes others; `notLoaded`: one of
    /// them may stand above the loaded pages.
    static func text(
        _ info: ErrorInfo, send: SendAvailability?, isGone: Bool = false, quoting: Bool = false,
        notLoaded: Bool = false
    ) -> LocalizedText {
        switch info.kind {
        // The links of the quotes count too.
        case .messageTooLong(let max) where quoting: return L10n.mobile_composer_too_long_quotes(count: Int64(max))
        case .messageTooLong(let max): return L10n.room_composer_too_long(count: Int64(max))
        case .notConnected, .notSignedIn: return L10n.mobile_composer_not_connected
        case .unknownRoom: return isGone ? L10n.mobile_room_closed_gone : L10n.room_timeline_not_sent
        case .encryptionRequired:
            switch send {
            case .encryptionRequired(let block)?:
                return ComposerLine.blocked(.encryptionRequired(block: block)) ?? L10n.e2e_composer_unavailable
            case .askUnencrypted?: return L10n.mobile_e2e_answer_first
            default: return L10n.e2e_composer_unavailable
            }
        case .refused(.roomNotWritable):
            return send.flatMap(ComposerLine.blocked) ?? L10n.mobile_refusal_room_not_writable
        case .refused(.commandNotSent): return L10n.mobile_refusal_command_not_sent
        case .invalidArgument where quoting:
            return notLoaded ? L10n.mobile_composer_quote_not_loaded : L10n.mobile_composer_quote_unavailable
        case .unauthorized: return L10n.mobile_error_unauthorized_other
        // The row stays when what failed works again: it says how it was.
        case .network, .rateLimited: return info.unsentText()
        case .server:
            let sentence = info.unsentText()
            // The general one gives the core's English reason.
            return sentence == Sentences.text(info) ? L10n.mobile_error_server_generic : sentence
        case .tls: return L10n.mobile_error_tls
        case .invalidUrl: return L10n.mobile_error_invalid_url
        default: return Sentences.text(info)
        }
    }

    static func text(
        _ error: any Error, send: SendAvailability?, isGone: Bool = false, quoting: Bool = false,
        notLoaded: Bool = false
    ) -> LocalizedText {
        guard let error = error as? FfiError else { return Sentences.text(error) }
        return text(error.info(), send: send, isGone: isGone, quoting: quoting, notLoaded: notLoaded)
    }

    /// The two lines of a failed row. One that may have arrived is never called "not sent".
    static func lines(_ info: ErrorInfo, maybeSent: Bool, send: SendAvailability) -> (
        text: LocalizedText, why: LocalizedText
    ) {
        if maybeSent { return (L10n.mobile_room_maybe_sent, L10n.mobile_room_maybe_sent_why) }
        let why = text(info, send: send)
        // Not the same words twice.
        return (L10n.room_timeline_not_sent, why == L10n.room_timeline_not_sent ? L10n.mobile_error_internal : why)
    }

    /// The lines of one that is sent by itself: no error, it only waits. `line`: what stands at the room's end now;
    /// `isLost`: it ends with the process (`MessageRow.lostWithApp`).
    static func lines(_ reason: WaitReason, line: ComposerLine, isLost: Bool) -> (
        text: LocalizedText, why: LocalizedText?
    ) {
        let lost = isLost ? L10n.mobile_composer_kept_until_closed : nil
        switch reason {
        case .connection:
            return (L10n.mobile_room_waiting, isLost ? L10n.mobile_room_waiting_lost : L10n.mobile_room_waiting_why)
        case .earlier: return (L10n.cache_waiting_earlier, lost)
        case .nextTry: return (L10n.cache_waiting_retry, lost)
        case .encryption: return (L10n.cache_waiting_key, lost)
        // "Send now" is off there: it promises nothing of it. Why nobody can write stands at the room's end too, that
        // the message is lost only here.
        case .roomKey where line != .field: return (L10n.cache_waiting_key, lost ?? line.why)
        case .roomKey: return (L10n.cache_waiting_key_plain, lost)
        }
    }

    /// `send` threw before it made a row: the message has not gone out. Of all else nobody knows it.
    static func isCertain(_ error: any Error) -> Bool {
        guard let kind = (error as? FfiError)?.info().kind else { return false }
        switch kind {
        case .invalidArgument, .unsupported, .notInitialized, .notSignedIn, .notConnected, .unknownServer, .unknownRoom,
            .encryptionRequired, .messageTooLong, .cleartextNotAllowed, .refused:
            return true
        case .internal, .invalidUrl, .network, .timeout, .certificate, .tls, .notRocketChat, .rateLimited,
            .unauthorized, .twoFactorInvalid, .server, .noLoginInProgress, .serverExists, .cancelled, .accountStopped,
            .storage:
            return false
        }
    }
}
