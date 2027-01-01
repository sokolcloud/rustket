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
        case .encryptionRequired(.locked): return closed(by: header.send)
        // Stricter than the facade, which would encrypt or, where the server allows it, send plain text.
        case _ where header.encryption.encrypted: return .closed(L10n.mobile_room_no_encrypted_writing)
        case .encryptionRequired: return closed(by: header.send)
        case .askUnencrypted(.roomOff, _): return .question(.roomOff)
        // Of a room that is encrypted.
        case .askUnencrypted: return .closed(L10n.mobile_room_no_encrypted_writing)
        case .allowed: return .field
        }
    }

    /// Nothing that is not encrypted may be sent there, or not before the person has said yes.
    static func refusesPlainText(_ header: RoomHeader) -> Bool {
        switch header.send {
        case .encryptionRequired, .askUnencrypted: return true
        default: return header.encryption.encrypted
        }
    }

    private static func closed(by send: SendAvailability) -> ComposerLine { blocked(send).map(closed) ?? .unknown }

    /// Why nobody can write; nil: one can, or nothing is known yet.
    var why: LocalizedText? {
        switch self {
        case .unknown, .field: return nil
        case .question(let why): return Self.text(of: why)
        case .closed(let why): return why
        }
    }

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
            case .keysLoading: return L10n.e2e_account_state_loading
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

/// The one sentence beside what was typed: over the field, or with a text that stands there without one.
public struct ComposerNote: Equatable, Sendable, Unprinted {
    /// The first one that applies stands: what somebody has to act on goes before what only informs.
    public enum Kind: Sendable {
        /// Why the last message came back.
        case error
        /// A message waits for the older pages with what it quotes, and can be stopped.
        case loading
        /// The text goes with the app.
        case kept
        /// A message before it is on its way, or not confirmed.
        case waiting
    }

    public let kind: Kind
    public let text: LocalizedText

    /// Nil also while nothing is known of the room: the words go by it.
    @MainActor
    static func of(_ composer: ComposerModel, header: RoomHeader?) -> ComposerNote? {
        guard let header, ComposerLine.of(header) != .unknown else { return nil }
        if let error = composer.error { return ComposerNote(kind: .error, text: error) }
        if composer.state == .loading {
            return ComposerNote(kind: .loading, text: L10n.mobile_composer_quote_loading)
        }
        if let kept = composer.keptNote {
            // The room may not be encrypted any more, or not yet as far as its header tells.
            let isEncrypted = header.encryption.encrypted
            return ComposerNote(kind: .kept, text: isEncrypted ? kept : L10n.mobile_composer_kept_until_closed)
        }
        return composer.note.map { ComposerNote(kind: .waiting, text: $0) }
    }

    /// The same of an edit that is open.
    @MainActor
    static func of(_ edit: MessageEdit, header: RoomHeader?) -> ComposerNote? {
        guard let header, ComposerLine.of(header) != .unknown else { return nil }
        if let error = edit.error { return ComposerNote(kind: .error, text: error) }
        if let kept = edit.keptNote {
            let isEncrypted = header.encryption.encrypted
            return ComposerNote(kind: .kept, text: isEncrypted ? kept : L10n.mobile_composer_kept_until_closed)
        }
        return nil
    }
}

extension ComposerLine {
    /// What a tap on the line opens, `state` being that of the account's keys. Nil: nothing.
    public static func opens(_ header: RoomHeader?, _ state: Encryption) -> EncryptionPage? {
        guard let header, case .encryptionRequired(let block) = header.send else { return nil }
        return EncryptionRules.opens(block, in: state)
    }

    @MainActor
    public static func opens(_ header: RoomHeader?, _ keys: EncryptionModel) -> EncryptionPage? {
        opens(header, keys.settled)
    }
}

extension RoomModel {
    public var composerNote: ComposerNote? {
        writing.edit.isOpen
            ? ComposerNote.of(writing.edit, header: header)
            : ComposerNote.of(writing.composer, header: header)
    }

    /// What stands behind why nobody can write. Nil also when it says the same: why a text came back may be that.
    public func note(behind reason: LocalizedText) -> LocalizedText? {
        composerNote.flatMap { $0.text == reason ? nil : $0.text }
    }
}

/// When a note is told by ear: once each time it comes, but that the text goes with the app once as long as that is so,
/// not with each new text. An error is told with its failure.
public struct NoteEar: Unprinted {
    private var last: ComposerNote?
    private var isLoading = false
    /// That a text goes with the app was told, and is so for the next one.
    private var isKeptTold = false
    /// It stands there and is not told yet: that is done once the page is before the person's eyes.
    public private(set) var untold: LocalizedText?

    public init() {}

    /// To be told of each change. `isBusy`: a message is on its way, and what a text waits for comes and goes with the
    /// text's first letter. `isKeptNowhere`: as of the composer; so does what is told of that.
    public mutating func next(_ note: ComposerNote?, isBusy: Bool, isKeptNowhere: Bool) {
        if !isKeptNowhere { isKeptTold = false }
        let wasLoading = isLoading
        isLoading = note?.kind == .loading
        if let note, isLoading {
            guard !wasLoading else { return }
            // The note in whose place it stands comes back after it, and is not told twice.
            if untold != nil { last = nil }
            untold = note.text
            return
        }
        if wasLoading { untold = nil }
        guard let note, note.kind == .kept || note.kind == .waiting else {
            // One that has gone untold comes as a new one.
            if !isBusy || untold != nil { last = nil }
            untold = nil
            return
        }
        if note.kind == .kept, isKeptTold {
            untold = nil
        } else if note != last {
            untold = note.text
        }
        last = note
    }

    /// What is to be told now.
    public mutating func tell() -> LocalizedText? {
        // In whichever words, it is one thing to tell.
        if untold != nil, last?.kind == .kept, !isLoading { isKeptTold = true }
        defer { untold = nil }
        return untold
    }
}
