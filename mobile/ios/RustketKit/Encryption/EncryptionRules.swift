import RustketCore

/// Over the rooms: how the encryption of the account stands, when the person has to know it.
public struct EncryptionBanner: Equatable, Sendable, Unprinted {
    public let text: LocalizedText
    public var detail: LocalizedText?
    /// The words of its button; nil: it has none.
    public var action: LocalizedText?
    /// What it opens; nil: it tries once more.
    public var opens: EncryptionPage?
    /// Off, not away.
    public var takesTap = false
    /// It has a cross, `L10n.e2e_later`.
    public var hasLater = false
}

/// What a button about the encryption opens.
public enum EncryptionPage: Equatable, Sendable { case unlock, save }

/// What stands in place of the messages of an encrypted room, or over them.
public struct EncryptionBody: Equatable, Sendable, Unprinted {
    public let title: LocalizedText
    public let words: LocalizedText
    /// The words of its button; nil: it has none.
    public var action: LocalizedText?
    public var opens: EncryptionPage?
}

/// The lock beside a message's time.
struct RowLock: Equatable, Sendable, Unprinted {
    let isClosed: Bool
    let words: LocalizedText
    /// Under the text.
    var note: LocalizedText?
}

/// The lock beside the field: whether what is typed there goes out encrypted.
public struct FieldMark: Equatable, Sendable, Unprinted {
    public let isClosed: Bool
    /// For the ear, as a part of the field's own words.
    public let words: LocalizedText
}

/// What is shown of the encryption (`mobile/rules/encryption.json`). The core decides; nothing here guesses.
public enum EncryptionRules {
    /// Of the row in "My account".
    public static func words(_ state: Encryption) -> LocalizedText {
        switch state {
        case .off: L10n.e2e_account_state_off
        case .loading: L10n.e2e_account_state_loading
        case .passphraseNeeded: L10n.e2e_account_state_locked
        case .passphraseToSave: L10n.mobile_e2e_state_to_save
        case .ready: L10n.e2e_account_state_ready
        case .readOnly: L10n.mobile_e2e_state_read_only
        case .failed: L10n.e2e_account_state_error
        }
    }

    /// `laterTapped`: the person has put the password off; `ourRetry`: a retry that they asked for is under way.
    public static func banner(_ state: Encryption, laterTapped: Bool, ourRetry: Bool) -> EncryptionBanner? {
        switch state {
        case .off, .loading, .ready: return nil
        case .passphraseNeeded:
            guard !laterTapped else { return nil }
            return EncryptionBanner(
                text: L10n.e2e_banner_enter_password, action: L10n.e2e_banner_enter_password_action,
                opens: .unlock, takesTap: true, hasLater: true)
        // Nothing puts it off: only this phone has the password.
        case .passphraseToSave:
            return EncryptionBanner(
                text: L10n.e2e_banner_save_password, action: L10n.e2e_banner_save_password_action, opens: .save,
                takesTap: true)
        case .readOnly: return EncryptionBanner(text: L10n.e2e_banner_disabled_by_admin)
        case .failed(let failure, _):
            return EncryptionBanner(
                text: L10n.e2e_banner_error, detail: why(failure), action: L10n.e2e_retry, takesTap: !ourRetry)
        }
    }

    static func why(_ failure: EncryptionFailure) -> LocalizedText {
        switch failure {
        case .network: L10n.errors_network
        case .server: L10n.mobile_error_server_generic
        case .storage: L10n.e2e_err_secret
        case .keysUnusable: L10n.e2e_err_crypto
        case .internal: L10n.e2e_err_internal
        }
    }

    /// What the banner, the account's row and a room without messages lead to.
    public static func opens(_ state: Encryption) -> EncryptionPage? {
        switch state {
        case .passphraseNeeded: .unlock
        case .passphraseToSave: .save
        case .off, .loading, .ready, .readOnly, .failed: nil
        }
    }

    /// What a locked message and the line in place of the field lead to: no saving opens them.
    static func unlocks(_ state: Encryption) -> EncryptionPage? { opens(state) == .unlock ? .unlock : nil }

    /// The words of the button that leads there.
    public static func action(_ page: EncryptionPage) -> LocalizedText {
        switch page {
        case .unlock: L10n.e2e_banner_enter_password_action
        case .save: L10n.e2e_banner_save_password_action
        }
    }

    static func lock(_ encrypted: EncryptedMark?, openLock: Bool) -> RowLock? {
        switch encrypted {
        case .decrypted?: RowLock(isClosed: true, words: L10n.e2e_encrypted_message)
        case .decryptedPlaintextEdited?:
            RowLock(isClosed: true, words: L10n.e2e_encrypted_message, note: L10n.e2e_msg_plaintext_edit)
        case nil: openLock ? RowLock(isClosed: false, words: L10n.e2e_msg_not_encrypted) : nil
        }
    }

    /// Beside the field. `isHeld`: `ComposerLine.held`; `isEditing`: the field is that of an edit, which goes out as its
    /// message did. Nil: there is none.
    public static func mark(_ sending: SendEncryption, isHeld: Bool, isEditing: Bool) -> FieldMark? {
        if isHeld || sending == .encrypted {
            return isEditing ? nil : FieldMark(isClosed: true, words: L10n.mobile_e2e_composer_encrypted)
        }
        return sending == .notEncrypted ? FieldMark(isClosed: false, words: L10n.e2e_composer_unencrypted) : nil
    }

    /// What is sent goes out readable, by the person's yes or where the server allows it.
    static func isReadable(_ sending: SendEncryption) -> Bool {
        switch sending {
        case .agreed, .notEncrypted: true
        case .encrypted, .off: false
        }
    }

    /// In place of a message's text. `RowContext` knows whether what it names is true and not said above already.
    static func placeholder(_ reason: EncryptedReason, saysPassword: Bool, saysWaiting: Bool) -> LocalizedText {
        switch reason {
        case .locked: saysPassword ? L10n.e2e_msg_locked : L10n.e2e_encrypted_message
        case .waiting: saysWaiting ? L10n.e2e_msg_waiting : L10n.e2e_encrypted_message
        case .noKey: L10n.e2e_msg_no_key
        case .keyError: L10n.e2e_msg_key_error
        case .unsupported: L10n.e2e_msg_unsupported
        // No sentence says "too large".
        case .tooLarge: L10n.e2e_encrypted_message
        }
    }

    /// What a tap on such a message opens.
    static func opens(_ reason: EncryptedReason, in state: Encryption) -> EncryptionPage? {
        reason == .locked ? unlocks(state) : nil
    }

    /// `room`: its name.
    public static func body(_ body: EncryptedBody, room: String) -> EncryptionBody {
        switch body {
        case .enterPassphrase:
            EncryptionBody(
                title: L10n.e2e_body_encrypted_title(room: room), words: L10n.e2e_body_enter_password,
                action: action(.unlock), opens: .unlock)
        case .savePassphrase:
            EncryptionBody(
                title: L10n.e2e_body_encrypted_title(room: room), words: L10n.e2e_body_save_password,
                action: action(.save), opens: .save)
        case .waitingKeys: EncryptionBody(title: L10n.e2e_body_waiting_title, words: L10n.e2e_body_waiting(room: room))
        }
    }

    /// What the line in place of the field opens.
    static func opens(_ block: EncryptionBlock, in state: Encryption) -> EncryptionPage? {
        block == .locked ? unlocks(state) : nil
    }
}

/// How the keys of an account stand for its rooms.
struct KeysNow: Equatable, Sendable {
    /// The last state that was not `Loading`.
    var settled = Encryption.loading
    /// The core is loading them just now.
    var isLoading = false
}

/// What an encrypted room showed before its keys were loaded anew, as after each return from the background.
struct HeldRoom: Sendable, Unprinted {
    private let body: EncryptedBody?
    private let key: RoomKeyState
    private let isMarked: Bool
    private let isLocked: Bool

    init?(_ header: RoomHeader, _ keys: KeysNow) {
        guard !Self.isLoading(header, keys) else { return nil }
        (body, key, isMarked) = (header.encryption.body, header.encryption.key, header.encryption.marked)
        isLocked = header.send == .encryptionRequired(block: .locked)
    }

    private static func isLoading(_ header: RoomHeader, _ keys: KeysNow) -> Bool {
        header.encryption.encrypted
            && (keys.isLoading || header.encryption.key == .establishing
                || header.send == .encryptionRequired(block: .keysLoading))
    }

    /// The header as it is drawn: while the keys load, with what the state before has not taken back. Never more may be
    /// sent by it than by the core's own.
    func header(_ now: RoomHeader, _ keys: KeysNow) -> RoomHeader {
        guard Self.isLoading(now, keys) else { return now }
        let body = now.encryption.body ?? (isStill(keys.settled) ? body : nil)
        let isLocked = isLocked && now.send == .encryptionRequired(block: .keysLoading) && Self.asks(keys.settled)
        let isStill = isKeyStill(keys.settled)
        return now.with(
            body: body, send: isLocked ? .encryptionRequired(block: .locked) : now.send,
            key: isStill ? key : now.encryption.key, marked: isStill ? isMarked : now.encryption.marked)
    }

    /// Where the server allows readable text a room without its key has no mark, and no `body` that says why. The words
    /// of what waits go by the key too.
    private func isKeyStill(_ state: Encryption) -> Bool {
        switch key {
        case .locked: Self.asks(state)
        case .waitingKeys, .ready, .failed: state == .ready || state == .passphraseToSave
        case .establishing, .off: false
        }
    }

    private func isStill(_ state: Encryption) -> Bool {
        switch body {
        case .enterPassphrase?: Self.asks(state)
        case .savePassphrase?: state == .passphraseToSave
        case .waitingKeys?: state == .ready || state == .passphraseToSave
        case nil: false
        }
    }

    private static func asks(_ state: Encryption) -> Bool { EncryptionRules.opens(state) == .unlock }
}

extension RoomHeader {
    /// All else as it is: a test compares every member.
    func with(body: EncryptedBody?, send: SendAvailability, key: RoomKeyState, marked: Bool) -> RoomHeader {
        let now = encryption
        guard body != now.body || send != self.send || key != now.key || marked != now.marked else { return self }
        return RoomHeader(
            name: name, kind: kind, avatarUrl: avatarUrl, topic: topic, send: send, canReact: canReact,
            dmStatus: dmStatus, threads: threads, threadsUnread: threadsUnread, unreadThreads: unreadThreads,
            upload: upload, uploadMaxBytes: uploadMaxBytes, join: join, detailsDigest: detailsDigest,
            encryption: RoomEncryption(
                encrypted: now.encrypted, key: key, body: body, sending: now.sending, canToggle: now.canToggle,
                canResetKey: now.canResetKey, filesEncrypted: now.filesEncrypted, marked: marked,
                search: now.search),
            videoCall: videoCall)
    }
}
