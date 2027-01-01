import Foundation
import RustketCore

@testable import RustketKit

/// `mobile/rules/encryption.json`, read as strictly as the room list's.
struct EncryptionTable: Decodable {
    let account: [AccountCase]
    let line: [LineCase]
    let mark: [MarkCase]
    let question: [QuestionCase]
    let lock: [LockCase]
    let placeholder: [PlaceholderCase]
    let body: [BodyCase]
    let tap: [TapCase]

    static func read() throws -> EncryptionTable {
        // <repo>/mobile/ios/RustketKitTests/Support/EncryptionTable.swift
        var mobile = URL(fileURLWithPath: #filePath)
        for _ in 0..<4 { mobile.deleteLastPathComponent() }
        let folder = KitFiles.folder("rules", root: mobile, bundleOf: EncryptionTableTests.self)
        let data = try Data(contentsOf: folder.appendingPathComponent("encryption.json"))
        return try JSONDecoder().decode(EncryptionTable.self, from: data)
    }

    private enum Member: String, CodingKey, CaseIterable {
        case account, line, mark, question, lock, placeholder, body, tap
    }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        account = try members.decode([AccountCase].self, forKey: .account)
        line = try members.decode([LineCase].self, forKey: .line)
        mark = try members.decode([MarkCase].self, forKey: .mark)
        question = try members.decode([QuestionCase].self, forKey: .question)
        lock = try members.decode([LockCase].self, forKey: .lock)
        placeholder = try members.decode([PlaceholderCase].self, forKey: .placeholder)
        body = try members.decode([BodyCase].self, forKey: .body)
        tap = try members.decode([TapCase].self, forKey: .tap)
    }

    /// The state of the account without what a failure says of itself.
    enum State: String, Decodable, CaseIterable {
        case off, loading, passphraseNeeded, passphraseToSave, ready, readOnly, failed

        var value: Encryption {
            switch self {
            case .off: .off
            case .loading: .loading
            case .passphraseNeeded: .passphraseNeeded(lastWrong: false)
            case .passphraseToSave: .passphraseToSave
            case .ready: .ready
            case .readOnly: .readOnly
            case .failed: .failed(failure: .network, retrying: false)
            }
        }
    }

    enum Failure: String, Decodable, CaseIterable {
        case network, server, storage, keysUnusable, `internal`

        var value: EncryptionFailure {
            switch self {
            case .network: .network
            case .server: .server
            case .storage: .storage
            case .keysUnusable: .keysUnusable
            case .internal: .internal
            }
        }
    }

    enum Page: String, Decodable, CaseIterable { case unlock, save }

    struct AccountCase: Decodable {
        struct Banner: Decodable, Equatable {
            let text: String
            let detail, action: String?
            let takesTap, later: Bool

            private enum Member: String, CodingKey, CaseIterable { case text, detail, action, takesTap, later }

            init(_ banner: EncryptionBanner) {
                (text, detail, action) = (banner.text.key, banner.detail?.key, banner.action?.key)
                (takesTap, later) = (banner.takesTap, banner.hasLater)
            }

            init(from decoder: Decoder) throws {
                let members = try decoder.members(Member.self)
                text = try members.decode(String.self, forKey: .text)
                detail = try members.decode(String?.self, forKey: .detail)
                action = try members.decode(String?.self, forKey: .action)
                takesTap = try members.decode(Bool.self, forKey: .takesTap)
                later = try members.decode(Bool.self, forKey: .later)
            }
        }

        let name: String
        let state: Encryption
        let laterTapped, ourRetry: Bool
        let words: String
        let banner: Banner?
        let opens: Page?

        private enum Member: String, CodingKey, CaseIterable {
            case name, state, laterTapped, ourRetry, words, banner, opens
        }
        private enum Failed: String, CodingKey, CaseIterable { case failed }
        private enum Why: String, CodingKey, CaseIterable { case failure, retrying }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            name = try members.decode(String.self, forKey: .name)
            let state = try members.superDecoder(forKey: .state)
            if let word = try state.word(State.self) {
                guard word != .failed else { throw Unknown(what: "a failure without a reason") }
                self.state = word.value
            } else {
                let why = try state.members(Failed.self).superDecoder(forKey: .failed).members(Why.self)
                self.state = .failed(
                    failure: try why.decode(Failure.self, forKey: .failure).value,
                    retrying: try why.decode(Bool.self, forKey: .retrying))
            }
            laterTapped = try members.decode(Bool.self, forKey: .laterTapped)
            ourRetry = try members.decode(Bool.self, forKey: .ourRetry)
            words = try members.decode(String.self, forKey: .words)
            banner = try members.decode(Banner?.self, forKey: .banner)
            opens = try members.decode(Page?.self, forKey: .opens)
        }
    }

    struct LineCase: Decodable {
        enum Block: String, Decodable, CaseIterable {
            case settingsUnknown, roomUnknown, locked, waitingKeys, unavailable, keysLoading

            var value: EncryptionBlock {
                switch self {
                case .settingsUnknown: .settingsUnknown
                case .roomUnknown: .roomUnknown
                case .locked: .locked
                case .waitingKeys: .waitingKeys
                case .unavailable: .unavailable
                case .keysLoading: .keysLoading
                }
            }
        }

        let name: String
        let block: Block
        let state: State
        let words, action: String?
        let opens: Page?
        let held: Bool

        private enum Member: String, CodingKey, CaseIterable { case name, block, state, words, action, opens, held }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            name = try members.decode(String.self, forKey: .name)
            block = try members.decode(Block.self, forKey: .block)
            state = try members.decode(State.self, forKey: .state)
            words = try members.decode(String?.self, forKey: .words)
            action = try members.decode(String?.self, forKey: .action)
            opens = try members.decode(Page?.self, forKey: .opens)
            held = try members.decode(Bool.self, forKey: .held)
        }
    }

    enum Lock: String, Decodable, CaseIterable { case open, closed }

    struct MarkCase: Decodable {
        let name: String
        let sending: FilesTable.Sending
        let held, editing: Bool
        let mark: Lock?
        let words: String?
        let emptyRoom, emptyThread: String

        private enum Member: String, CodingKey, CaseIterable {
            case name, sending, held, editing, mark, words, emptyRoom, emptyThread
        }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            name = try members.decode(String.self, forKey: .name)
            sending = try members.decode(FilesTable.Sending.self, forKey: .sending)
            held = try members.decode(Bool.self, forKey: .held)
            editing = try members.decode(Bool.self, forKey: .editing)
            mark = try members.decode(Lock?.self, forKey: .mark)
            words = try members.decode(String?.self, forKey: .words)
            emptyRoom = try members.decode(String.self, forKey: .emptyRoom)
            emptyThread = try members.decode(String.self, forKey: .emptyThread)
        }
    }

    struct QuestionCase: Decodable {
        enum Why: String, Decodable, CaseIterable {
            case roomOff, serverOff, noKey

            var value: UnencryptedReason {
                switch self {
                case .roomOff: .roomOff
                case .serverOff: .serverOff
                case .noKey: .noKey
                }
            }
        }

        let name: String
        let why: Why
        let keyLocked: Bool
        let words: String
        let help: String?

        private enum Member: String, CodingKey, CaseIterable { case name, why, keyLocked, words, help }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            name = try members.decode(String.self, forKey: .name)
            why = try members.decode(Why.self, forKey: .why)
            keyLocked = try members.decode(Bool.self, forKey: .keyLocked)
            words = try members.decode(String.self, forKey: .words)
            help = try members.decode(String?.self, forKey: .help)
        }
    }

    struct LockCase: Decodable {
        enum Mark: String, Decodable, CaseIterable {
            case decrypted, decryptedPlaintextEdited

            var value: EncryptedMark { self == .decrypted ? .decrypted : .decryptedPlaintextEdited }
        }

        let name: String
        let encrypted: Mark?
        let openLock: Bool
        let lock: Lock?
        let words, note: String?

        private enum Member: String, CodingKey, CaseIterable { case name, encrypted, openLock, lock, words, note }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            name = try members.decode(String.self, forKey: .name)
            encrypted = try members.decode(Mark?.self, forKey: .encrypted)
            openLock = try members.decode(Bool.self, forKey: .openLock)
            lock = try members.decode(Lock?.self, forKey: .lock)
            words = try members.decode(String?.self, forKey: .words)
            note = try members.decode(String?.self, forKey: .note)
        }
    }

    struct PlaceholderCase: Decodable {
        enum Reason: String, Decodable, CaseIterable {
            case locked, waiting, noKey, keyError, unsupported, tooLarge

            var value: EncryptedReason {
                switch self {
                case .locked: .locked
                case .waiting: .waiting
                case .noKey: .noKey
                case .keyError: .keyError
                case .unsupported: .unsupported
                case .tooLarge: .tooLarge
                }
            }
        }

        let name: String
        enum Key: String, Decodable, CaseIterable {
            case locked, establishing, waitingKeys, ready, failed, off

            var value: RoomKeyState {
                switch self {
                case .locked: .locked
                case .establishing: .establishing
                case .waitingKeys: .waitingKeys
                case .ready: .ready
                case .failed: .failed
                case .off: .off
                }
            }
        }

        let reason: Reason
        let explained: Bool
        let state: State
        /// Nil: not known where the row stands.
        let key: Key?
        let words: String
        let opensUnlock: Bool

        private enum Member: String, CodingKey, CaseIterable {
            case name, reason, explained, state, key, words, opensUnlock
        }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            name = try members.decode(String.self, forKey: .name)
            reason = try members.decode(Reason.self, forKey: .reason)
            explained = try members.decode(Bool.self, forKey: .explained)
            state = try members.decode(State.self, forKey: .state)
            key = try members.decode(Key?.self, forKey: .key)
            words = try members.decode(String.self, forKey: .words)
            opensUnlock = try members.decode(Bool.self, forKey: .opensUnlock)
        }
    }

    struct BodyCase: Decodable {
        enum Body: String, Decodable, CaseIterable {
            case enterPassphrase, savePassphrase, waitingKeys

            var value: EncryptedBody {
                switch self {
                case .enterPassphrase: .enterPassphrase
                case .savePassphrase: .savePassphrase
                case .waitingKeys: .waitingKeys
                }
            }
        }

        struct Shows: Decodable {
            let title, words: String
            let action: String?
            let opens: Page?

            private enum Member: String, CodingKey, CaseIterable { case title, words, action, opens }

            init(from decoder: Decoder) throws {
                let members = try decoder.members(Member.self)
                title = try members.decode(String.self, forKey: .title)
                words = try members.decode(String.self, forKey: .words)
                action = try members.decode(String?.self, forKey: .action)
                opens = try members.decode(Page?.self, forKey: .opens)
            }
        }

        let name: String
        let body: Body?
        let shows: Shows?

        private enum Member: String, CodingKey, CaseIterable { case name, body, shows }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            name = try members.decode(String.self, forKey: .name)
            body = try members.decode(Body?.self, forKey: .body)
            shows = try members.decode(Shows?.self, forKey: .shows)
        }
    }

    struct TapCase: Decodable {
        enum Tapped: String, Decodable, CaseIterable { case send, retry }
        enum Goes: String, Decodable, CaseIterable { case encrypted, readable }
        enum Then: String, Decodable, CaseIterable { case sent, back }

        let name: String
        let tapped: Tapped
        let lock: Lock?
        let now: Goes
        let then: Then
        let words: String?

        private enum Member: String, CodingKey, CaseIterable { case name, tapped, lock, now, then, words }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            name = try members.decode(String.self, forKey: .name)
            tapped = try members.decode(Tapped.self, forKey: .tapped)
            lock = try members.decode(Lock?.self, forKey: .lock)
            now = try members.decode(Goes.self, forKey: .now)
            then = try members.decode(Then.self, forKey: .then)
            words = try members.decode(String?.self, forKey: .words)
        }
    }
}
