import Foundation
import RustketCore

@testable import RustketKit

/// The list `placeholder` of `mobile/rules/encryption.json`, which holds Android's rule too, read as strictly
/// as `RoomListTable`. The iPhone app does not read the other lists yet, nor `opensUnlock`.
struct PlaceholderCase: Decodable {
    let name: String
    let reason: EncryptedReason
    /// The room's body says why.
    let explained: Bool
    let state: Encryption
    /// Nil: not known where the row stands.
    let key: RoomKeyState?
    let words: String

    static func read() throws -> [PlaceholderCase] {
        // <repo>/mobile/ios/RustketKitTests/Support/PlaceholderTable.swift
        var mobile = URL(fileURLWithPath: #filePath)
        for _ in 0..<4 { mobile.deleteLastPathComponent() }
        let folder = KitFiles.folder("rules", root: mobile, bundleOf: RowValueTests.self)
        let data = try Data(contentsOf: folder.appendingPathComponent("encryption.json"))
        return try JSONDecoder().decode(Table.self, from: data).placeholder
    }

    private struct Table: Decodable { let placeholder: [PlaceholderCase] }

    private enum Member: String, CodingKey, CaseIterable {
        case name, reason, explained, state, key, words, opensUnlock
    }

    private enum Reason: String, Decodable {
        case locked, waiting, noKey, keyError, unsupported, tooLarge

        var reason: EncryptedReason {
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

    private enum State: String, Decodable {
        case off, loading, passphraseNeeded, passphraseToSave, ready, readOnly, failed

        var encryption: Encryption {
            switch self {
            case .off: .off
            case .loading: .loading
            case .passphraseNeeded: .passphraseNeeded(lastWrong: false)
            case .passphraseToSave: .passphraseToSave
            case .ready: .ready
            case .readOnly: .readOnly
            case .failed: .failed(failure: .network, retrying: true)
            }
        }
    }

    private enum Key: String, Decodable {
        case locked, establishing, waitingKeys, ready, failed, off

        var state: RoomKeyState {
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

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        reason = try members.decode(Reason.self, forKey: .reason).reason
        explained = try members.decode(Bool.self, forKey: .explained)
        state = try members.decode(State.self, forKey: .state).encryption
        key = try members.decode(Key?.self, forKey: .key)?.state
        words = try members.decode(String.self, forKey: .words)
        _ = try members.decode(Bool.self, forKey: .opensUnlock)
    }
}
