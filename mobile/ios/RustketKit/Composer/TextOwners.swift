import RustketCore

/// Whose the texts of a workspace are, and whether they may be shown and written. They are shown only to the user id
/// that they belong to: before it is known who is signed in nothing of them is there.
struct TextOwners: Unprinted {
    enum Step { case nothing, opens, reads, deletes }

    /// Who is signed in; nil: nobody, or it is not known yet who.
    private var user: String?
    /// Whose the texts in memory are; nil: there are none.
    private var owner: String?
    /// The memory has what the file holds, or stands in its place.
    private(set) var isRead: Bool
    /// The person has signed out, and nobody has signed in since.
    private(set) var isClosed = false
    /// The workspace is being removed.
    var isHeld = false

    init(isRead: Bool) { self.isRead = isRead }

    /// It is known who is signed in.
    var isKnown: Bool { !isClosed && user != nil }

    /// Their texts are here.
    var isOpen: Bool { isKnown && isRead }

    /// Whose texts may stand in the file; nil: it is not to be written.
    var writes: String? { isRead && !isClosed && !isHeld ? owner : nil }

    /// The texts in memory are theirs, also while nothing may be written.
    func holds(_ user: String) -> Bool { owner == user }

    mutating func entered() { isClosed = false }

    mutating func signedIn(_ user: String) -> Step {
        guard !isClosed, user != self.user else { return .nothing }
        self.user = user
        defer { owner = user }
        guard let owner, owner != user else { return isRead ? .opens : .reads }
        // Whatever the file holds is not theirs.
        isRead = true
        return .deletes
    }

    /// The file was read, with the texts of `user`. Nil: it is not wanted any more. Else whether they are of whoever is
    /// signed in.
    mutating func read(user texts: String?) -> Bool? {
        guard isKnown, !isRead else { return nil }
        isRead = true
        return texts == user
    }

    mutating func sessionEnded() { user = nil }

    mutating func signedOut() {
        (user, owner) = (nil, nil)
        (isRead, isClosed) = (true, true)
    }
}

/// Whether the texts of a room may lie on the disk and in the core's draft. The list and the open room each tell of the
/// encryption: whichever says it first counts. Less than what is known is said only by a header that was taken fresh with
/// `snapshot()`: one that comes with a timeline can be older, and has no number to tell it by.
struct RoomSecrecy {
    enum Level: Comparable {
        case plain
        /// It is not known, or the person was not asked yet: nothing new is written.
        case unsure
        case secret
    }

    private var ofRow = false
    private var ofRoom = Level.plain

    var level: Level { ofRow ? .secret : ofRoom }

    mutating func saw(rowIsEncrypted: Bool) {
        ofRow = rowIsEncrypted
        // Once it is off again the room asks first, which the list does not tell.
        if rowIsEncrypted { ofRoom = .secret }
    }

    /// True: it says less than what is known, and was not fresh.
    mutating func saw(_ header: RoomHeader, isFresh: Bool) -> Bool {
        if header.encryption.encrypted {
            ofRoom = .secret
            return false
        }
        switch header.send {
        case .allowed:
            guard isFresh || ofRoom == .plain else { return true }
            ofRoom = .plain
        case .encryptionRequired, .askUnencrypted: ofRoom = max(ofRoom, .unsure)
        // The person's rights hide what the encryption says.
        case .notJoined, .archived, .muted, .readOnly, .youBlocked, .blockedByPartner: break
        }
        return false
    }
}
