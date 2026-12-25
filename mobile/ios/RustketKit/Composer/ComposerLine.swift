import RustketCore

/// What stands at the lower end of a room. The one place that decides whether somebody may write there, asked with
/// the newest header: at the tap, and directly before a call (`SendCall`).
public enum ComposerLine: Equatable, Sendable, Unprinted {
    /// Nothing is known of the room yet: nothing is said, and the line keeps its height.
    case unknown
    case field
    /// The room was encrypted and is not any more: before anything goes out the person says that they know it. In
    /// place of the field, with `text(of:)` and one button, `L10n.e2e_ask_agree`.
    case question(UnencryptedReason)
    /// Nobody writes here, with the sentence that says why.
    case closed(LocalizedText)

    public static func of(_ header: RoomHeader?) -> ComposerLine {
        guard let header else { return .unknown }
        switch header.send {
        // The person's rights come first, also in an encrypted room.
        case .notJoined, .archived, .muted, .readOnly, .youBlocked, .blockedByPartner: return closed(by: header.send)
        // Stricter than the facade, which would encrypt or, where the server allows it, send plain text.
        case _ where header.encryption.encrypted: return .closed(L10n.mobile_room_no_encrypted_writing)
        case .encryptionRequired: return closed(by: header.send)
        case .askUnencrypted(.roomOff, _): return .question(.roomOff)
        // Of a room that is encrypted.
        case .askUnencrypted: return .closed(L10n.mobile_room_no_encrypted_writing)
        case .allowed: return .field
        }
    }

    private static func closed(by send: SendAvailability) -> ComposerLine { blocked(send).map(closed) ?? .unknown }

    public static func text(of question: UnencryptedReason) -> LocalizedText {
        switch question {
        case .roomOff: return L10n.e2e_ask_room_off
        case .serverOff: return L10n.e2e_ask_server_off
        case .noKey: return L10n.e2e_ask_no_key
        }
    }

    /// What stands in the empty field: that nothing is encrypted here, where the person agreed to that.
    public static func placeholder(_ header: RoomHeader?) -> LocalizedText {
        guard let header, header.encryption.sending == .agreed else { return L10n.room_composer_placeholder }
        return L10n.room_composer_placeholder_room_readable(room: header.name)
    }

    /// Why the facade takes no message; nil: it takes one.
    static func blocked(_ send: SendAvailability) -> LocalizedText? {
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
        case .askUnencrypted(let why, _): return text(of: why)
        case .notJoined: return L10n.room_composer_block_not_subscribed
        case .archived: return L10n.room_composer_block_archived
        case .muted: return L10n.room_composer_block_muted
        case .readOnly: return L10n.room_composer_block_read_only
        case .youBlocked: return L10n.room_composer_block_you_blocked
        case .blockedByPartner: return L10n.room_composer_block_blocked
        }
    }
}
