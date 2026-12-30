/// What may stay in the file of a room while nobody knows whether it is encrypted: what was read from it or written into
/// it, in the hands in which it is by now. A text that changes hands is no new one, and nothing new comes in by it.
struct WrittenTexts: Unprinted {
    enum Move: Unprinted {
        /// The draft of the page is a message now.
        case took(chat: Chat, number: Int)
        /// The message stands in front of the draft again.
        case returned(number: Int, chat: Chat)
        /// The server has the message, or the person has thrown it away.
        case ended(number: Int)
        /// The draft of the page has no text any more, or of its quotes only those with these ids.
        case emptied(chat: Chat, text: Bool, keeps: Set<String>)
        /// Of the edits of the page only those of these messages are left.
        case edited(chat: Chat, keeps: Set<String>)
        /// The thread is gone: its messages are the room's, and its edits go.
        case gone(thread: Chat)
        /// These messages of a thread that is gone stand in front of the room's draft, and behind them, with `draft`, the
        /// thread's.
        case handedOn(thread: Chat, back: [Int], draft: Bool)
        /// The room is encrypted, and its threads with it.
        case banned(rid: String, numbers: Set<Int>)
        /// They belong to nobody here any more.
        case forgotten
    }

    private(set) var drafts: [Chat: KeptTexts.Draft] = [:]
    private(set) var messages: [Int: KeptTexts.Message] = [:]
    private(set) var edits: [Chat: [KeptTexts.Edit]] = [:]
    /// Since the write began that is under way, each with the revision that it was made after: the write may have taken
    /// the texts before it.
    private var moves: [(revision: Int, move: Move)] = []

    mutating func move(_ move: Move, after revision: Int) {
        apply(move)
        moves.append((revision, move))
    }

    mutating func writeBegins() { moves = [] }

    /// The file holds `texts`. `revision`: the one that was written.
    mutating func hold(_ texts: KeptTexts, revision: Int) {
        hold(texts)
        for (after, move) in moves where after >= revision { apply(move) }
    }

    /// The file was read.
    mutating func hold(_ texts: KeptTexts) {
        (drafts, edits) = (texts.drafts, texts.edits)
        messages = Dictionary(texts.messages.map { ($0.number, $0) }) { $1 }
    }

    private mutating func apply(_ move: Move) {
        switch move {
        case .took(let chat, let number):
            guard let draft = drafts.removeValue(forKey: chat) else { return }
            messages[number] = KeptTexts.Message(
                number: number, chat: chat, text: draft.text, quotes: draft.quotes, at: draft.at)
        case .returned(let number, let chat):
            guard let message = messages.removeValue(forKey: number) else { return }
            let draft = drafts[chat]
            drafts[chat] = KeptTexts.Draft(
                Written.back(message.written, draft?.written ?? .none), at: max(message.at, draft?.at ?? 0))
        case .ended(let number): messages[number] = nil
        case .emptied(let chat, let text, let ids):
            guard let draft = drafts[chat] else { return }
            let rest = KeptTexts.Draft(
                text: text ? "" : draft.text, quotes: draft.quotes.filter { ids.contains($0.id) }, at: draft.at)
            drafts[chat] = rest.isEmpty ? nil : rest
        case .edited(let chat, let ids):
            let rest = edits[chat]?.filter { ids.contains($0.message) } ?? []
            edits[chat] = rest.isEmpty ? nil : rest
        case .gone(let thread):
            messages = messages.mapValues { $0.chat == thread ? $0.ofRoom : $0 }
            edits[thread] = nil
        case .handedOn(let thread, let numbers, let takesDraft):
            let before = numbers.compactMap { messages.removeValue(forKey: $0) }.map { ($0.text, $0.at) }
            let draft = takesDraft ? drafts.removeValue(forKey: thread) : nil
            let texts = before + (draft.map { [($0.text, $0.at)] } ?? [])
            for (text, at) in texts.reversed() where !text.isEmpty {
                let draft = drafts[thread.room]
                drafts[thread.room] = KeptTexts.Draft(
                    text: ComposerText.back(text, draft?.text ?? ""), quotes: draft?.quotes ?? [],
                    at: max(at, draft?.at ?? 0))
            }
        case .banned(let rid, let numbers):
            drafts = drafts.filter { $0.key.rid != rid }
            edits = edits.filter { $0.key.rid != rid }
            for number in numbers { messages[number] = nil }
        case .forgotten: (drafts, messages, edits) = ([:], [:], [:])
        }
    }
}
