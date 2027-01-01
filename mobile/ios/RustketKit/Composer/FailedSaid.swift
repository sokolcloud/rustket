import RustketCore

/// The messages that failed or wait to be sent by themselves, and of which that was not said yet. It counts also when
/// the row was never seen on its way: without a network a send fails within milliseconds, and the timelines between are
/// skipped. One that waits is said once, however often it is tried. The first timeline only fills what is known.
struct FailedSaid: Unprinted {
    /// The place of a timeline among those of its room.
    struct At: Equatable, Sendable {
        let epoch: UInt64
        let version: UInt64

        init(_ room: TimelineSnapshot) { (epoch, version) = (room.epoch, room.version) }

        /// Shows what `other` shows, or what came after it; so does another timeline.
        func has(_ other: At) -> Bool { epoch != other.epoch || version >= other.version }
    }

    /// A retry that the core took: the timeline before it, and the first that shows its start or its end already.
    private struct Retry {
        let before: At
        let after: At
    }

    private struct Known {
        /// The timeline in which it was seen so first.
        let at: At
        let isWaiting: Bool
    }

    private var known: [String: Known]?
    /// Those that were said to wait.
    private var waited: Set<String> = []
    /// Those not judged yet.
    private var retries: [String: Retry] = [:]

    var hasBegun: Bool { known != nil }

    /// From `after` on it is new when this row fails or waits. `next` is to be asked again: it may do so already.
    mutating func retried(_ id: String, before: TimelineSnapshot, after: TimelineSnapshot) {
        retries[id] = Retry(before: At(before), after: At(after))
        waited.remove(id)
    }

    /// The rows of which it is to be said now.
    mutating func next(_ room: TimelineSnapshot) -> [MessageRow] {
        let (now, unsent) = (At(room), room.rows.filter(\.isUnsent))
        let judged = retries.filter { now.has($0.value.after) }
        defer {
            for id in judged.keys { retries[id] = nil }
            // Not of a timeline from before the person's tap.
            for row in unsent where row.isWaiting && retries[row.id] == nil { waited.insert(row.id) }
        }
        func seen(_ row: MessageRow) -> Known { Known(at: now, isWaiting: row.isWaiting) }
        guard let old = known else {
            known = Dictionary(unsent.map { ($0.id, seen($0)) }) { first, _ in first }
            return []
        }
        let new = unsent.filter { row in
            guard let since = old[row.id], since.isWaiting == row.isWaiting else {
                return !row.isWaiting || !waited.contains(row.id)
            }
            // The same before the retry and after it: again. One that was said since is not.
            guard let retry = judged[row.id], retry.after.epoch == now.epoch else { return false }
            return since.at.epoch == retry.before.epoch && since.at.version <= retry.before.version
        }
        // A row that is only gone for now, as in a timeline that loads anew, stays known.
        let (there, stillUnsent) = (Set(room.rows.map(\.id)), Set(unsent.map(\.id)))
        var next = old.filter { !there.contains($0.key) || stillUnsent.contains($0.key) }
        for row in unsent where next[row.id]?.isWaiting != row.isWaiting { next[row.id] = seen(row) }
        for row in new { next[row.id] = seen(row) }
        known = next
        return new
    }
}

/// Something about the messages of ours, to be said by VoiceOver once for each id.
public struct WritingSaid: Equatable, Sendable, Unprinted {
    public let id: Int
    /// One after the other.
    private let texts: [LocalizedText]
    /// Of the last of them.
    private let why: LocalizedText?

    init(id: Int, _ texts: LocalizedText..., why: LocalizedText? = nil) {
        self.init(id: id, texts, why: why)
    }

    private init(id: Int, _ texts: [LocalizedText], why: LocalizedText? = nil) {
        self.id = id
        self.texts = texts
        self.why = why
    }

    /// Of one row why it was not sent, of several their number, those that may have been sent and those that go out by
    /// themselves apart. `header`: the room's now.
    init?(id: Int, unsent rows: [MessageRow], in header: RoomHeader) {
        guard let row = rows.first else { return nil }
        guard rows.count == 1 else {
            let waiting = rows.count(where: \.isWaiting)
            let unsure = rows.count(where: { $0.maybeSent && !$0.isWaiting })
            let not = rows.count - unsure - waiting
            var texts: [LocalizedText] = []
            if not > 0 { texts.append(L10n.mobile_room_not_sent_count(count: "\(not)")) }
            if unsure > 0 { texts.append(L10n.mobile_room_maybe_sent_count(count: "\(unsure)")) }
            if waiting > 0 { texts.append(L10n.mobile_room_waiting_count(count: "\(waiting)")) }
            self.init(id: id, texts)
            return
        }
        switch row.delivery {
        case .sent, .sending: return nil
        case .waiting(let reason):
            let lines = SendFailure.lines(
                reason, line: ComposerLine.of(header), sending: header.encryption.sending, isLost: row.lostWithApp)
            self.init(id: id, [lines.text], why: lines.why)
        case .failed(let error):
            let lines = SendFailure.lines(
                error, maybeSent: row.maybeSent, send: header.send, sending: header.encryption.sending)
            self.init(id: id, [lines.text], why: lines.why == L10n.mobile_room_maybe_sent_why ? nil : lines.why)
        }
    }

    public func words(_ texts: Texts) -> String {
        let said = self.texts.map(texts.resolve).joined(separator: ", ")
        guard let why else { return said }
        return SpokenRules.about(said, texts.resolve(why))
    }
}
