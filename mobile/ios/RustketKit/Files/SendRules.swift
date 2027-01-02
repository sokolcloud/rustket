import RustketCore

/// Where a file comes from.
public enum FileSource: Hashable, Sendable, CaseIterable {
    case photos, camera, files, clipboard

    /// A picture or a film from there is sent without the place where it was made. What the person takes out of "Files"
    /// goes as it is.
    var isCleaned: Bool { self != .files }
}

/// Whether and how files go out of a room (`mobile/rules/files.json`, `button`, `route`, `yes`).
public enum AttachRules {
    /// At most so many stand in the sheet.
    public static let most = 10
    /// The largest one where the server names no limit.
    static let mostBytes: UInt64 = 2 << 30

    /// The button beside the field. `isEditing`: the field is that of an edit. A connection is not asked for: the core
    /// keeps the file.
    public static func mayAttach(_ header: RoomHeader?, isEditing: Bool) -> Bool {
        guard let header, header.upload == .allowed, !isEditing else { return false }
        // Files of an encrypted room are not sent yet.
        return ComposerLine.of(header) == .field && !header.encryption.encrypted
    }

    /// In bytes.
    static func limit(_ header: RoomHeader?) -> UInt64 { min(header?.uploadMaxBytes ?? mostBytes, mostBytes) }
}

enum FileRoute: Equatable, Sendable, Unprinted {
    case plain
    case encrypted
    /// The room is encrypted, or was.
    case plainInEncryptedRoom
    case refused(LocalizedText)

    static func of(_ header: RoomHeader) -> FileRoute {
        switch header.upload {
        case .off, .offInDirectMessages: return .refused(L10n.room_composer_upload_disabled)
        case .blocked: return .refused(ComposerLine.blocked(header.send) ?? L10n.mobile_refusal_room_not_writable)
        case .encrypted: return .refused(L10n.e2e_files_unencrypted_refused)
        case .allowed: break
        }
        if header.encryption.filesEncrypted { return .encrypted }
        let isReadable =
            header.encryption.encrypted || [.agreed, .notEncrypted].contains(header.encryption.sending)
        return isReadable ? .plainInEncryptedRoom : .plain
    }
}

/// What a tap on the sheet's button agrees to.
struct SendYes: Equatable, Sendable, Unprinted {
    let route: FileRoute
    /// The room's question, which the same tap answers.
    let why: UnencryptedReason?
    /// The button says so.
    let isUnencrypted: Bool
    /// `FileOptions.readable`.
    let isReadable: Bool

    init(_ route: FileRoute, why: UnencryptedReason?, sending: SendEncryption) {
        (self.route, self.why) = (route, why)
        isUnencrypted = why != nil || route == .plainInEncryptedRoom
        isReadable = isUnencrypted && (why.map { $0 == .noKey } ?? (sending != .agreed))
    }

    init(_ header: RoomHeader) {
        let why: UnencryptedReason? = if case .askUnencrypted(let why, _) = header.send { why } else { nil }
        self.init(.of(header), why: why, sending: header.encryption.sending)
    }

    var refusal: LocalizedText? { if case .refused(let why) = route { why } else { nil } }
}

/// What stands in the row of a file on its way (`strip`).
enum UploadWords {
    /// Nil: it is not known how much there is.
    static func percent(_ row: UploadRow) -> Int? {
        guard row.state == .uploading, row.size > 0 else { return nil }
        return Int((Double(min(row.sent, row.size)) / Double(row.size) * 100).rounded(.down))
    }

    /// Why it failed. `limit`: of the room now; `size`: how it is written.
    static func failure(
        _ error: ErrorInfo, asks: Bool = false, limit: UInt64?, size: (UInt64) -> String?
    ) -> LocalizedText {
        if asks { return L10n.cache_waiting_ask }
        switch error.kind {
        case .refused(.fileTooLarge):
            return limit.flatMap(size).map { L10n.room_composer_upload_too_large(max: $0) }
                ?? L10n.mobile_refusal_file_too_large
        case .invalidArgument: return L10n.mobile_send_files_read_failed
        case .encryptionRequired: return L10n.mobile_e2e_file_not_encrypted
        default: return SendFailure.text(error, send: nil)
        }
    }
}

/// What is said of the files that the end of an earlier process cut off (`cut`).
enum CutWords {
    private static let mostRooms = 3

    static func of(_ files: [CutUpload]) -> LocalizedText? {
        guard let first = files.first else { return nil }
        var rooms: [String] = []
        for room in files.compactMap(\.roomName) where !rooms.contains(room) { rooms.append(room) }
        let count = Int64(files.count)
        guard let room = rooms.first else { return L10n.mobile_uploads_cut_unknown(count: count) }
        if files.count == 1, let file = first.file { return L10n.mobile_uploads_cut_file(file: file, room: room) }
        let named = rooms.prefix(mostRooms) + (rooms.count > mostRooms ? ["…"] : [])
        return L10n.mobile_uploads_cut(count: count, rooms: named.joined(separator: ", "))
    }
}

extension FileTypes {
    static func symbol(_ type: String?) -> FileSymbol {
        guard let type = clean(type) else { return .other }
        if type.hasPrefix("image/") { return .picture }
        if type.hasPrefix("video/") { return .video }
        return type.hasPrefix("audio/") ? .audio : .other
    }

    /// Whether the file itself can stand as a small picture of it: never an SVG.
    static func isDrawn(_ type: String?) -> Bool { symbol(type) == .picture && clean(type) != "image/svg+xml" }
}
