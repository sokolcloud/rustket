import RustketCore

/// What a folded section says of the rooms it hides.
public enum FoldMark: Equatable, Sendable {
    case count(Badge)
    case dot(BadgeTone, rooms: UInt64)
}

public struct SectionHeader: Equatable, Sendable, Unprinted {
    public let id: String
    public let title: TextLabel
    public let folded: Bool
    /// Only while folded.
    public let mark: FoldMark?
}

/// One line of the list.
public enum RoomItem: Identifiable, Equatable, Sendable, Unprinted {
    case header(SectionHeader)
    case room(RoomRow, key: String)

    /// Stays the same from list to list.
    public var id: String {
        switch self {
        case .header(let header): return "s:\(header.id)"
        case .room(_, let key): return key
        }
    }
}

/// The room list as the screen draws it.
public struct RoomListView: Equatable, Sendable, Unprinted {
    /// 0: no list computed yet.
    public let revision: UInt64
    /// What the list was computed with.
    public let filter: String
    public let items: [RoomItem]
    /// With the rooms of folded sections.
    public let roomCount: Int
    /// The first load of this sign-in is in the list: only then an empty one means "no rooms".
    public let loaded: Bool
    private let sections: [RoomSection]

    /// `texts`: the rooms in which something of the person's waits that the core does not know of.
    init(_ list: RoomListSnapshot, folded: Set<String>, texts: Set<String> = []) {
        let list = texts.isEmpty ? list : list.marked(texts)
        var items: [RoomItem] = []
        var seen: Set<String> = []
        for section in list.sections {
            let isFolded = folded.contains(section.id)
            items.append(
                .header(
                    SectionHeader(
                        id: section.id, title: section.title, folded: isFolded,
                        mark: isFolded ? SectionRules.mark(section) : nil)))
            guard !isFolded else { continue }
            for row in section.rooms {
                // A room is in one section; were one in two, two equal keys would confuse the list.
                let isFirst = seen.insert(row.rid).inserted
                items.append(.room(row, key: isFirst ? "r:\(row.rid)" : "r:\(section.id)/\(row.rid)"))
            }
        }
        revision = list.revision
        filter = list.filter
        self.items = items
        roomCount = list.sections.reduce(0) { $0 + $1.rooms.count }
        loaded = list.loaded
        sections = list.sections
    }

    static let empty = RoomListView(.none, folded: [])

    /// Also of a folded section.
    public func row(_ rid: String) -> RoomRow? { sections.row(rid) }
}

extension RoomListSnapshot {
    /// As the facade gives it before the first list.
    static let none = RoomListSnapshot(revision: 0, filter: "", loaded: false, sections: [])

    /// These rooms have the mark of a draft.
    func marked(_ rids: Set<String>) -> RoomListSnapshot {
        let sections = sections.map { section in
            guard section.rooms.contains(where: { !$0.hasDraft && rids.contains($0.rid) }) else { return section }
            return RoomSection(
                id: section.id, kind: section.kind, title: section.title,
                rooms: section.rooms.map { rids.contains($0.rid) ? $0.withDraft : $0 }, folded: section.folded)
        }
        return RoomListSnapshot(
            revision: revision, filter: filter, loaded: loaded, sections: sections, unreadTotal: unreadTotal,
            caughtUp: caughtUp)
    }
}

extension RoomRow {
    /// A field of the facade with a default that is missing here is lost without a word: `RoomListViewTests`.
    fileprivate var withDraft: RoomRow {
        RoomRow(
            rid: rid, kind: kind, name: name, roomName: roomName, avatarUrl: avatarUrl, indicator: indicator,
            favorite: favorite, muted: muted, readOnly: readOnly, encrypted: encrypted, invited: invited,
            hasDraft: true,
            dmStatus: dmStatus, lastActivityMs: lastActivityMs, preview: preview, read: read,
            lastSeenMs: lastSeenMs, lastMessageMs: lastMessageMs, lastMessageOwn: lastMessageOwn,
            unsent: unsent)
    }
}

extension [RoomSection] {
    func row(_ rid: String) -> RoomRow? {
        for section in self {
            if let row = section.rooms.first(where: { $0.rid == rid }) { return row }
        }
        return nil
    }
}

public enum SectionRules {
    /// Never a sum of ours: a row does not tell that its room hides its unread state.
    static func mark(_ section: RoomSection) -> FoldMark? {
        guard let folded = section.folded else { return nil }
        let tone = RowRules.tone(folded.variant)
        return folded.dot ? .dot(tone, rooms: folded.rooms) : .count(Badge(count: folded.count, tone: tone))
    }

    public static func spoken(_ header: SectionHeader, texts: Texts) -> Spoken {
        var value = [header.folded ? L10n.mobile_rooms_collapsed : L10n.mobile_rooms_expanded]
        let mark: (count: UInt64, tone: BadgeTone)? =
            switch header.mark {
            case .count(let badge)?: (badge.count, badge.tone)
            case .dot(let tone, let rooms)?: (rooms, tone)
            case nil: nil
            }
        if let mark {
            value.append(L10n.sidebar_unread_collapsed(count: String(mark.count)))
            if let kind = RowRules.badgeKindText(mark.tone) { value.append(kind) }
        }
        return Spoken(label: texts.resolve(header.title), value: RowRules.joined(value.map(texts.resolve)))
    }
}

/// The folded sections of each user who signed in on one workspace, for the life of the process.
struct FoldMemory: Unprinted {
    private(set) var folded: Set<String> = []
    /// Nil: nobody is signed in, or it is not known yet who.
    private(set) var user: String?
    private var others: [String: Set<String>] = [:]

    mutating func toggle(_ section: String) {
        if folded.remove(section) == nil { folded.insert(section) }
    }

    mutating func signedIn(_ user: String) {
        guard user != self.user else { return }
        // What was folded before the user was known is theirs too.
        let own = self.user == nil ? folded : []
        signedOut()
        self.user = user
        folded = own.union(others.removeValue(forKey: user) ?? [])
    }

    mutating func signedOut() {
        if let user { others[user] = folded }
        user = nil
        folded = []
    }
}
