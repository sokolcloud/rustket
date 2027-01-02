import Foundation

/// What was typed and is not on the server, of one person on one workspace, as it stands in the file.
struct KeptTexts: Equatable, Sendable, Unprinted {
    /// Why a text is never on the disk, nor in the core's draft, also once the room is plain again. It changes hands
    /// with the text, and goes only when that has been empty. Never in the file.
    enum Secret: Sendable {
        /// It was typed in an encrypted room.
        case typed
        /// The room became encrypted under it.
        case turned
    }

    /// A quoted message. No word of it: that is somebody else's, and would outlive a message that they delete.
    struct Quote: Equatable, Sendable, Unprinted {
        let id: String
        /// When it was sent, in ms since 1970; nil: not known.
        let at: Int64?
    }

    /// Of the quotes alone too: `text` is empty then.
    struct Draft: Equatable, Sendable, Unprinted {
        let text: String
        let quotes: [Quote]
        /// When it was changed last, in ms since 1970.
        let at: Int64
    }

    /// A message from the tap on "Send" until the server is known to have it.
    struct Message: Equatable, Sendable, Unprinted {
        /// Of this process; not in the file.
        var number = 0
        let chat: Chat
        /// Nil: the call has not returned yet. In a file: of an app that gave none.
        var id: String?
        /// The id with which it goes out, made before its call; in the file it is the message's id. Nil: the core makes it.
        var newId: String?
        let text: String
        let quotes: [Quote]
        let at: Int64
        var secret: Secret?
    }

    /// An edit of a message that is changed and not on the server.
    struct Edit: Equatable, Sendable, Unprinted {
        let message: String
        /// The message's text as the edit began; nil: not known, or not to be looked at any more.
        let base: String?
        let text: String
        /// When the message was sent, in ms since 1970; nil: not known.
        var atMs: Int64?
        /// When it was changed last, in ms since 1970; of an edit in a page's desk nobody knows it.
        var at: Int64 = 0
        /// Of `base` too.
        var secret: Secret?
    }

    /// In UTF-8. More than any server takes; a longer text stays in memory only.
    static let longest = 1 << 20

    let user: String
    var drafts: [Chat: Draft] = [:]
    /// In the order of the taps.
    var messages: [Message] = []
    /// Those of each page in the order in which they are to be opened.
    var edits: [Chat: [Edit]] = [:]

    static func fits(_ text: String) -> Bool { text.utf8.count <= longest }
}

extension KeptTexts.Draft {
    init(_ written: Written, at: Int64) {
        self.init(text: written.text, quotes: written.kept, at: at)
    }

    var isEmpty: Bool { text.isEmpty && quotes.isEmpty }

    var written: Written { Written(text, quotes) }
}

extension KeptTexts.Edit {
    func isSame(as other: Self) -> Bool {
        (message, base, text, atMs) == (other.message, other.base, other.text, other.atMs)
    }

    func hidden(_ why: KeptTexts.Secret) -> Self {
        var edit = self
        edit.secret = secret ?? why
        return edit
    }

    /// With what was typed since of the same message behind it.
    func back(_ since: Self) -> Self {
        Self(
            message: message, base: base, text: ComposerText.back(text, since.text), atMs: atMs ?? since.atMs,
            at: max(at, since.at), secret: secret ?? since.secret)
    }

    /// Those of the file, `before`, and those since: what was open stays so.
    static func back(_ before: [Self], _ since: [Self]) -> [Self] {
        since.map { edit in before.first { $0.message == edit.message }?.back(edit) ?? edit }
            + before.filter { edit in !since.contains { $0.message == edit.message } }
    }

    var fits: Bool { KeptTexts.fits(text) && base.map(KeptTexts.fits) ?? true }
}

extension KeptTexts.Message {
    var written: Written { Written(text, quotes) }

    /// Its thread is gone.
    var ofRoom: Self {
        Self(number: number, chat: chat.room, id: id, newId: newId, text: text, quotes: [], at: at, secret: secret)
    }
}

extension Written {
    fileprivate init(_ text: String, _ quotes: [KeptTexts.Quote]) {
        self.init(text: text, quotes: quotes.map { Quote(id: $0.id, atMs: $0.at, words: nil) })
    }

    /// What of the quotes is kept.
    var kept: [KeptTexts.Quote] { quotes.map { KeptTexts.Quote(id: $0.id, at: $0.atMs) } }
}

extension KeptTexts {
    private struct File: Codable {
        struct Draft: Codable {
            let text: String
            let quotes: Quotes?
            let at: Int64
        }
        struct Message: Codable {
            let rid: String
            /// Here and below nil: it is of the room itself.
            let thread: String?
            let id: String?
            let text: String
            let quotes: Quotes?
            let at: Int64
        }
        var v = KeptTexts.version
        let user: String
        /// Of the rooms themselves, by their ids.
        let drafts: [String: Draft]
        let unsent: [Message]
        let edits: Edits?
        let threadDrafts: ThreadDrafts?
    }

    /// The drafts of the threads: of those of one room `drafts` could hold only one, and an app of before would take it
    /// for the room's. Each is read by itself, as the edits are.
    private struct ThreadDrafts: Codable {
        private struct Entry: Codable {
            let rid: String
            let thread: String
            let text: String
            let quotes: Quotes?
            let at: Int64
        }
        private struct Read: Decodable {
            let entry: Entry?
            init(from decoder: Decoder) { entry = try? Entry(from: decoder) }
        }

        let all: [Chat: KeptTexts.Draft]

        /// Nil: there are none, and nothing of them is written.
        init?(_ all: [Chat: KeptTexts.Draft]) {
            self.all = all.filter { $0.key.thread != nil }
            if self.all.isEmpty { return nil }
        }

        init(from decoder: Decoder) {
            let read = ((try? [Read](from: decoder)) ?? []).compactMap(\.entry)
            all = Dictionary(
                read.map {
                    let draft = KeptTexts.Draft(text: $0.text, quotes: $0.quotes?.all ?? [], at: $0.at)
                    return (Chat(rid: $0.rid, thread: $0.thread), draft)
                }, uniquingKeysWith: { $1 })
        }

        func encode(to encoder: Encoder) throws {
            try all.sorted { KeptTexts.isBefore($0.key, $1.key) }.compactMap { chat, draft in
                chat.thread.map {
                    Entry(rid: chat.rid, thread: $0, text: draft.text, quotes: Quotes(draft.quotes), at: draft.at)
                }
            }.encode(to: encoder)
        }
    }

    private static func isBefore(_ one: Chat, _ other: Chat) -> Bool {
        (one.rid, one.thread ?? "") < (other.rid, other.thread ?? "")
    }

    /// Of all pages. Each is read by itself, as the quotes are: whatever is damaged is left out, and the rest stays.
    private struct Edits: Codable {
        private struct Entry: Codable {
            let rid: String
            let id: String
            let base: String?
            let text: String
            let at: Int64
            let atMs: Int64?
            let thread: String?
        }
        private struct Read: Decodable {
            let entry: Entry?
            init(from decoder: Decoder) { entry = try? Entry(from: decoder) }
        }

        let all: [Chat: [KeptTexts.Edit]]

        /// Nil: there are none, and nothing of them is written.
        init?(_ all: [Chat: [KeptTexts.Edit]]) {
            self.all = all.mapValues { $0.filter(\.fits) }.filter { !$0.value.isEmpty }
            if self.all.isEmpty { return nil }
        }

        init(from decoder: Decoder) {
            let read = ((try? [Read](from: decoder)) ?? []).compactMap(\.entry)
            let known = read.filter { (1...KeptTexts.longestId).contains($0.id.utf8.count) }
            all = Dictionary(grouping: known) { Chat(rid: $0.rid, thread: $0.thread) }.mapValues { entries in
                entries.map {
                    KeptTexts.Edit(message: $0.id, base: $0.base, text: $0.text, atMs: $0.atMs, at: $0.at)
                }
            }
        }

        func encode(to encoder: Encoder) throws {
            try all.sorted { KeptTexts.isBefore($0.key, $1.key) }.flatMap { chat, edits in
                edits.map {
                    Entry(
                        rid: chat.rid, id: $0.message, base: $0.base, text: $0.text, at: $0.at, atMs: $0.atMs,
                        thread: chat.thread)
                }
            }.encode(to: encoder)
        }
    }

    /// The facade knows no message with a longer id, in UTF-8.
    private static let longestId = 255

    /// Each is read by itself: whatever is damaged is left out, and the text stays.
    private struct Quotes: Codable {
        private struct Entry: Codable {
            let id: String
            let at: Int64?
        }
        private struct Read: Decodable {
            let entry: Entry?
            init(from decoder: Decoder) { entry = try? Entry(from: decoder) }
        }

        let all: [KeptTexts.Quote]

        /// Nil: there are none, and nothing of them is written.
        init?(_ all: [KeptTexts.Quote]) {
            if all.isEmpty { return nil }
            self.all = all
        }

        init(from decoder: Decoder) {
            let read = (try? [Read](from: decoder)) ?? []
            all = read.compactMap(\.entry).filter { (1...KeptTexts.longestId).contains($0.id.utf8.count) }
                .map { KeptTexts.Quote(id: $0.id, at: $0.at) }
        }

        func encode(to encoder: Encoder) throws {
            try all.map { Entry(id: $0.id, at: $0.at) }.encode(to: encoder)
        }
    }

    private struct Version: Decodable { let v: Int }

    private struct OtherVersion: Error {}

    /// The same with quotes, edits and threads: the app without them reads the file too, and leaves them out.
    private static let version = 1

    /// Nil: there is nothing to keep.
    func encoded() throws -> Data? {
        let fitting = drafts.filter { Self.fits($1.text) }
        let ofRooms = fitting.filter { $0.key.thread == nil }.map {
            ($0.key.rid, File.Draft(text: $0.value.text, quotes: Quotes($0.value.quotes), at: $0.value.at))
        }
        let file = File(
            user: user, drafts: Dictionary(uniqueKeysWithValues: ofRooms),
            unsent: messages.filter { Self.fits($0.text) }.map {
                File.Message(
                    rid: $0.chat.rid, thread: $0.chat.thread, id: $0.id ?? $0.newId, text: $0.text,
                    quotes: Quotes($0.quotes), at: $0.at)
            },
            edits: Edits(edits), threadDrafts: ThreadDrafts(fitting))
        let isEmpty =
            file.drafts.isEmpty && file.unsent.isEmpty && file.edits == nil && file.threadDrafts == nil
        return isEmpty ? nil : try JSONEncoder().encode(file)
    }

    init(decoding data: Data) throws {
        guard try JSONDecoder().decode(Version.self, from: data).v == Self.version else { throw OtherVersion() }
        let file = try JSONDecoder().decode(File.self, from: data)
        user = file.user
        drafts = file.threadDrafts?.all ?? [:]
        for (rid, draft) in file.drafts {
            drafts[Chat(rid: rid)] = Draft(text: draft.text, quotes: draft.quotes?.all ?? [], at: draft.at)
        }
        messages = file.unsent.map {
            Message(
                chat: Chat(rid: $0.rid, thread: $0.thread), id: $0.id, text: $0.text, quotes: $0.quotes?.all ?? [],
                at: $0.at)
        }
        edits = file.edits?.all ?? [:]
    }
}
