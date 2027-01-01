import Foundation
import RustketCore

@testable import RustketKit

extension Records {
    static func context() -> RowContext {
        RowContext(header(), formats: RowRecords.formats(), texts: .english, me: "maya", now: noon)
    }
}

/// The lists of `mobile/rules/files.json` for files that are sent, read as strictly as the others.
extension FilesTable {
    enum Upload: String, Decodable, CaseIterable {
        case allowed, off, offInDirectMessages, blocked, encrypted

        var value: UploadAvailability {
            switch self {
            case .allowed: .allowed
            case .off: .off
            case .offInDirectMessages: .offInDirectMessages
            case .blocked: .blocked
            case .encrypted: .encrypted
            }
        }
    }

    enum Send: String, Decodable {
        case allowed, readOnly, archived, muted, notJoined, keysLoading

        var value: SendAvailability {
            switch self {
            case .allowed: .allowed
            case .readOnly: .readOnly
            case .archived: .archived
            case .muted: .muted
            case .notJoined: .notJoined
            case .keysLoading: .encryptionRequired(block: .keysLoading)
            }
        }
    }

    enum Sending: String, Decodable, CaseIterable {
        case off, encrypted, agreed, notEncrypted

        var value: SendEncryption {
            switch self {
            case .off: .off
            case .encrypted: .encrypted
            case .agreed: .agreed
            case .notEncrypted: .notEncrypted
            }
        }
    }

    enum Goes: String, Decodable, CaseIterable {
        case plain, encrypted, plainInEncryptedRoom, refused

        init(_ route: FileRoute) {
            switch route {
            case .plain: self = .plain
            case .encrypted: self = .encrypted
            case .plainInEncryptedRoom: self = .plainInEncryptedRoom
            case .refused: self = .refused
            }
        }
    }

    struct ButtonCase: Decodable {
        let name: String
        let upload: Upload
        let send: Send
        let editing, shown, takesTap: Bool

        private enum Member: String, CodingKey, CaseIterable { case name, upload, send, editing, shown, takesTap }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            name = try members.decode(String.self, forKey: .name)
            upload = try members.decode(Upload.self, forKey: .upload)
            send = try members.decode(Send.self, forKey: .send)
            editing = try members.decode(Bool.self, forKey: .editing)
            shown = try members.decode(Bool.self, forKey: .shown)
            takesTap = try members.decode(Bool.self, forKey: .takesTap)
        }
    }

    struct RouteCase: Decodable {
        let name: String
        let header: RoomHeader
        let goes: Goes
        let why: String?

        private enum Member: String, CodingKey, CaseIterable {
            case name, upload, send, encrypted, filesEncrypted, sending, goes, why
        }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            name = try members.decode(String.self, forKey: .name)
            header = Records.header(
                send: try members.decode(Send.self, forKey: .send).value,
                encrypted: try members.decode(Bool.self, forKey: .encrypted),
                sending: try members.decode(Sending.self, forKey: .sending).value,
                upload: try members.decode(Upload.self, forKey: .upload).value,
                filesEncrypted: try members.decode(Bool.self, forKey: .filesEncrypted))
            goes = try members.decode(Goes.self, forKey: .goes)
            why = try members.decode(String?.self, forKey: .why)
        }
    }

    struct YesCase: Decodable {
        let name: String
        let route: FileRoute
        let why: UnencryptedReason?
        let sending: Sending
        let unencrypted, readable: Bool

        private enum Member: String, CodingKey, CaseIterable { case name, goes, why, sending, unencrypted, readable }
        private enum Why: String, Decodable { case roomOff, serverOff, noKey }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            name = try members.decode(String.self, forKey: .name)
            switch try members.decode(Goes.self, forKey: .goes) {
            case .plain: route = .plain
            case .encrypted: route = .encrypted
            case .plainInEncryptedRoom: route = .plainInEncryptedRoom
            case .refused: throw Unknown(what: "goes")
            }
            switch try members.decode(Why?.self, forKey: .why) {
            case .roomOff?: why = .roomOff
            case .serverOff?: why = .serverOff
            case .noKey?: why = .noKey
            case nil: why = nil
            }
            sending = try members.decode(Sending.self, forKey: .sending)
            unencrypted = try members.decode(Bool.self, forKey: .unencrypted)
            readable = try members.decode(Bool.self, forKey: .readable)
        }
    }

    struct SheetCase: Decodable {
        enum Answer: String, Decodable, CaseIterable { case taken, refused, wordsRefused, unread }

        struct File: Decodable {
            let file: String
            let answer: Answer

            private enum Member: String, CodingKey, CaseIterable { case file, answer }

            init(from decoder: Decoder) throws {
                let members = try decoder.members(Member.self)
                file = try members.decode(String.self, forKey: .file)
                answer = try members.decode(Answer.self, forKey: .answer)
            }
        }

        struct Call: Decodable, Equatable {
            let file: String
            let words: String?

            private enum Member: String, CodingKey, CaseIterable { case file, words }

            init(_ file: String, _ words: String?) { (self.file, self.words) = (file, words) }

            init(from decoder: Decoder) throws {
                let members = try decoder.members(Member.self)
                file = try members.decode(String.self, forKey: .file)
                words = try members.decode(String?.self, forKey: .words)
            }
        }

        let name, words, wordsLeft: String
        let files: [File]
        let calls: [Call]
        let stays: [String]
        let wordsRefused: Bool

        private enum Member: String, CodingKey, CaseIterable {
            case name, words, files, calls, stays, wordsLeft, wordsRefused
        }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            name = try members.decode(String.self, forKey: .name)
            words = try members.decode(String.self, forKey: .words)
            files = try members.decode([File].self, forKey: .files)
            calls = try members.decode([Call].self, forKey: .calls)
            stays = try members.decode([String].self, forKey: .stays)
            wordsLeft = try members.decode(String.self, forKey: .wordsLeft)
            wordsRefused = try members.decode(Bool.self, forKey: .wordsRefused)
        }
    }

    struct StripCase: Decodable {
        enum Shows: String, Decodable, CaseIterable { case waiting, progress, failed }

        let name: String
        let row: UploadRow
        let limit: UInt64?
        let shows: Shows
        let percent: Int?
        let key, behind: String?

        private enum Member: String, CodingKey, CaseIterable {
            case name, state, size, sent, error, refusal, asks, maybeSent, limit, shows, percent, key, behind
        }
        private enum State: String, Decodable { case waiting, uploading, failed }
        private enum Kind: String, Decodable { case refused, invalidArgument, encryptionRequired, network, timeout }
        private enum Why: String, Decodable { case fileTooLarge, roomNotWritable, filesMustBeEncrypted }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            name = try members.decode(String.self, forKey: .name)
            let refusal: Refusal? =
                switch try members.decode(Why?.self, forKey: .refusal) {
                case .fileTooLarge?: .fileTooLarge
                case .roomNotWritable?: .roomNotWritable
                case .filesMustBeEncrypted?: .filesMustBeEncrypted
                case nil: nil
                }
            let kind: ErrorKind?
            switch (try members.decode(Kind?.self, forKey: .error), refusal) {
            case (.refused?, let refusal?): kind = .refused(refusal: refusal)
            case (.invalidArgument?, nil): kind = .invalidArgument
            case (.encryptionRequired?, nil): kind = .encryptionRequired
            case (.network?, nil): kind = .network
            case (.timeout?, nil): kind = .timeout
            case (nil, nil): kind = nil
            default: throw Unknown(what: "error")
            }
            let state: UploadState
            switch (try members.decode(State.self, forKey: .state), kind) {
            case (.waiting, nil): state = .waiting
            case (.uploading, nil): state = .uploading
            case (.failed, let kind?): state = .failed(error: ErrorInfo(kind: kind, reason: nil))
            default: throw Unknown(what: "state")
            }
            row = UploadRow(
                id: "u", name: "a.pdf", size: try members.decode(UInt64.self, forKey: .size),
                sent: try members.decode(UInt64.self, forKey: .sent), state: state,
                asks: try members.decode(Bool.self, forKey: .asks),
                maybeSent: try members.decode(Bool.self, forKey: .maybeSent))
            limit = try members.decode(UInt64?.self, forKey: .limit)
            shows = try members.decode(Shows.self, forKey: .shows)
            percent = try members.decode(Int?.self, forKey: .percent)
            key = try members.decode(String?.self, forKey: .key)
            behind = try members.decode(String?.self, forKey: .behind)
        }
    }

    struct CutCase: Decodable {
        struct File: Decodable {
            let room, file: String?

            private enum Member: String, CodingKey, CaseIterable { case room, file }

            init(from decoder: Decoder) throws {
                let members = try decoder.members(Member.self)
                room = try members.decode(String?.self, forKey: .room)
                file = try members.decode(String?.self, forKey: .file)
            }
        }

        let name: String
        let files: [File]
        let key, file, rooms: String?
        let count: Int64?

        private enum Member: String, CodingKey, CaseIterable { case name, files, key, count, file, rooms }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            name = try members.decode(String.self, forKey: .name)
            files = try members.decode([File].self, forKey: .files)
            key = try members.decode(String?.self, forKey: .key)
            count = try members.decode(Int64?.self, forKey: .count)
            file = try members.decode(String?.self, forKey: .file)
            rooms = try members.decode(String?.self, forKey: .rooms)
        }
    }
}
