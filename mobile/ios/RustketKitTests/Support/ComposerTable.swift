import Foundation
import RustketCore

@testable import RustketKit

/// `mobile/rules/composer.json`, read as strictly as the room list's.
struct ComposerTable: Decodable {
    let back: [BackCase]
    let excerpt: [ExcerptCase]
    let quotes: [QuotesCase]
    let older: [OlderCase]
    let failure: [FailureCase]

    static func read() throws -> ComposerTable {
        // <repo>/mobile/ios/RustketKitTests/Support/ComposerTable.swift
        var mobile = URL(fileURLWithPath: #filePath)
        for _ in 0..<4 { mobile.deleteLastPathComponent() }
        let folder = KitFiles.folder("rules", root: mobile, bundleOf: SendFailureTests.self)
        let data = try Data(contentsOf: folder.appendingPathComponent("composer.json"))
        return try JSONDecoder().decode(ComposerTable.self, from: data)
    }

    private enum Member: String, CodingKey, CaseIterable { case back, excerpt, quotes, older, failure }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        back = try members.decode([BackCase].self, forKey: .back)
        excerpt = try members.decode([ExcerptCase].self, forKey: .excerpt)
        quotes = try members.decode([QuotesCase].self, forKey: .quotes)
        older = try members.decode([OlderCase].self, forKey: .older)
        failure = try members.decode([FailureCase].self, forKey: .failure)
    }
}

struct BackCase: Decodable {
    let name, taken, typed, text: String

    private enum Member: String, CodingKey, CaseIterable { case name, taken, typed, text }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        taken = try members.decode(String.self, forKey: .taken)
        typed = try members.decode(String.self, forKey: .typed)
        text = try members.decode(String.self, forKey: .text)
    }
}

struct ExcerptCase: Decodable {
    let name, line, shown: String

    private enum Member: String, CodingKey, CaseIterable { case name, line, shown }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        line = try members.decode(String.self, forKey: .line)
        shown = try members.decode(String.self, forKey: .shown)
    }
}

struct QuotesCase: Decodable {
    let name: String
    let sent, since, quotes: [String]

    private enum Member: String, CodingKey, CaseIterable { case name, sent, since, quotes }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        sent = try members.decode([String].self, forKey: .sent)
        since = try members.decode([String].self, forKey: .since)
        quotes = try members.decode([String].self, forKey: .quotes)
    }
}

struct OlderCase: Decodable {
    let name: String
    let ids: [String]
    /// One for each of `ids`.
    let at: [Int64?]
    let rows: [String]
    let loadedFrom: Int64?
    let hasMoreBefore, failed, needsOlder, notLoaded: Bool

    private enum Member: String, CodingKey, CaseIterable {
        case name, ids, at, rows, loadedFrom, hasMoreBefore, failed, needsOlder, notLoaded
    }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        ids = try members.decode([String].self, forKey: .ids)
        at = try members.decode([Int64?].self, forKey: .at)
        guard at.count == ids.count else { throw Unknown(what: "a time") }
        rows = try members.decode([String].self, forKey: .rows)
        loadedFrom = try members.decode(Int64?.self, forKey: .loadedFrom)
        hasMoreBefore = try members.decode(Bool.self, forKey: .hasMoreBefore)
        failed = try members.decode(Bool.self, forKey: .failed)
        needsOlder = try members.decode(Bool.self, forKey: .needsOlder)
        notLoaded = try members.decode(Bool.self, forKey: .notLoaded)
    }
}

struct FailureCase: Decodable {
    let name: String
    let kind: ErrorKind
    /// Nil: there is no header yet.
    let send: SendAvailability?
    let quoting, notLoaded: Bool
    let key: String

    private enum Member: String, CodingKey, CaseIterable { case name, kind, refusal, send, quoting, notLoaded, key }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        let word = try members.decode(String.self, forKey: .kind)
        if let refusal = try members.decode(String?.self, forKey: .refusal) {
            guard word == "refused", let known = Self.refusals[refusal] else { throw Unknown(what: "refusal") }
            kind = .refused(refusal: known)
        } else {
            guard let known = Self.kinds[word] else { throw Unknown(what: "kind") }
            kind = known
        }
        if try members.decodeNil(forKey: .send) {
            send = nil
        } else {
            send = try Self.send(members.superDecoder(forKey: .send))
        }
        quoting = try members.decode(Bool.self, forKey: .quoting)
        notLoaded = try members.decode(Bool.self, forKey: .notLoaded)
        key = try members.decode(String.self, forKey: .key)
    }

    private static func send(_ decoder: Decoder) throws -> SendAvailability {
        enum Word: String, Decodable {
            case allowed, notJoined, archived, muted, readOnly, youBlocked, blockedByPartner
        }
        enum Required: String, CodingKey, CaseIterable { case encryptionRequired }
        enum Asked: String, CodingKey, CaseIterable { case askUnencrypted }
        enum Reason: String, Decodable { case roomOff, serverOff, noKey }
        enum Block: String, Decodable {
            case settingsUnknown, roomUnknown, locked, waitingKeys, unavailable, keysLoading
        }
        switch try decoder.word(Word.self) {
        case .allowed?: return .allowed
        case .notJoined?: return .notJoined
        case .archived?: return .archived
        case .muted?: return .muted
        case .readOnly?: return .readOnly
        case .youBlocked?: return .youBlocked
        case .blockedByPartner?: return .blockedByPartner
        case nil:
            if let asked = try? decoder.members(Asked.self) {
                switch try asked.decode(Reason.self, forKey: .askUnencrypted) {
                case .roomOff: return .askUnencrypted(why: .roomOff, keyLocked: false)
                case .serverOff: return .askUnencrypted(why: .serverOff, keyLocked: false)
                case .noKey: return .askUnencrypted(why: .noKey, keyLocked: false)
                }
            }
            switch try decoder.members(Required.self).decode(Block.self, forKey: .encryptionRequired) {
            case .settingsUnknown: return .encryptionRequired(block: .settingsUnknown)
            case .roomUnknown: return .encryptionRequired(block: .roomUnknown)
            case .locked: return .encryptionRequired(block: .locked)
            case .waitingKeys: return .encryptionRequired(block: .waitingKeys)
            case .unavailable: return .encryptionRequired(block: .unavailable)
            case .keysLoading: return .encryptionRequired(block: .keysLoading)
            }
        }
    }

    /// By the table's words. Not in it, since the apps differ there: `notSignedIn`, `notConnected`, `unknownRoom`.
    static let kinds: [String: ErrorKind] = [
        "internal": .internal, "invalidArgument": .invalidArgument, "unsupported": .unsupported,
        "notInitialized": .notInitialized, "invalidUrl": .invalidUrl, "network": .network, "timeout": .timeout,
        "certificate": .certificate(host: nil), "tls": .tls, "notRocketChat": .notRocketChat,
        "rateLimited": .rateLimited(retryAfterMs: nil), "unauthorized": .unauthorized(rejection: .other),
        "twoFactorInvalid": .twoFactorInvalid, "server": .server, "noLoginInProgress": .noLoginInProgress,
        "unknownServer": .unknownServer, "serverExists": .serverExists(serverId: "s"),
        "encryptionRequired": .encryptionRequired, "messageTooLong": .messageTooLong(max: 5000),
        "cancelled": .cancelled, "accountStopped": .accountStopped, "cleartextNotAllowed": .cleartextNotAllowed,
        "storage": .storage(failure: .other),
    ]

    private static let refusals: [String: Refusal] = [
        "notAllowed": .notAllowed, "messageLocked": .messageLocked, "roomNotWritable": .roomNotWritable,
        "commandNotSent": .commandNotSent, "messageGone": .messageGone, "notSent": .notSent, "encrypted": .encrypted,
        "unknownEmoji": .unknownEmoji, "threadsOff": .threadsOff, "fileTooLarge": .fileTooLarge,
        "uploadsOff": .uploadsOff, "fileEmpty": .fileEmpty, "fileTypeNotAllowed": .fileTypeNotAllowed,
        "tooManyUploads": .tooManyUploads, "nameTaken": .nameTaken, "nameInvalid": .nameInvalid,
        "wrongJoinCode": .wrongJoinCode, "unknownUser": .unknownUser, "lastOwner": .lastOwner,
        "notInRoom": .notInRoom, "noChange": .noChange, "unknownCommand": .unknownCommand, "appCommand": .appCommand,
        "passwordRejected": .passwordRejected, "secondFactorRequired": .secondFactorRequired,
        "encryptionNotWaiting": .encryptionNotWaiting, "encryptionPassphraseWrong": .encryptionPassphraseWrong,
        "encryptedTooLarge": .encryptedTooLarge, "editUnreadable": .editUnreadable,
        "editUnavailable": .editUnavailable, "editPlaintextRefused": .editPlaintextRefused,
        "editStartUnknown": .editStartUnknown, "changedMeanwhile": .changedMeanwhile,
        "encryptionChanged": .encryptionChanged,
        "encryptionPassphraseWeak": .encryptionPassphraseWeak, "encryptionRoomNoKey": .encryptionRoomNoKey,
        "fileHashMismatch": .fileHashMismatch, "fileKeyMissing": .fileKeyMissing, "imageTooLarge": .imageTooLarge,
        "filesMustBeEncrypted": .filesMustBeEncrypted, "callsNoProvider": .callsNoProvider,
        "callsNotEnabled": .callsNotEnabled, "callOver": .callOver, "callLinkRefused": .callLinkRefused,
        "forwardRefused": .forwardRefused, "maybeEncrypted": .maybeEncrypted,
        "encryptionUnknown": .encryptionUnknown, "messageIdRefused": .messageIdRefused, "other": .other,
    ]
}
