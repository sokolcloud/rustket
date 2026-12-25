import RustketCore

/// The messages that failed and of which that was not said yet. A failure counts also when the row was never seen on
/// its way: without a network a send fails within milliseconds, and the timelines between are skipped. The first
/// timeline only fills what is known.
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

    /// The failures known, with the timeline in which each was seen first.
    private var known: [String: At]?
    /// Those not judged yet.
    private var retries: [String: Retry] = [:]

    var hasBegun: Bool { known != nil }

    /// From `after` on a failure of this row is a new one. `next` is to be asked again: it may be there already.
    mutating func retried(_ id: String, before: TimelineSnapshot, after: TimelineSnapshot) {
        retries[id] = Retry(before: At(before), after: At(after))
    }

    /// The rows whose failure is to be said now.
    mutating func next(_ room: TimelineSnapshot) -> [MessageRow] {
        let (now, failed) = (At(room), room.rows.filter(\.isFailed))
        guard let old = known else {
            known = Dictionary(failed.map { ($0.id, now) }) { first, _ in first }
            return []
        }
        let judged = retries.filter { now.has($0.value.after) }
        let new = failed.filter { row in
            guard let since = old[row.id] else { return true }
            // Failed before the retry and failed after it: again. One that was said since is not.
            guard let retry = judged[row.id], retry.after.epoch == now.epoch else { return false }
            return since.epoch == retry.before.epoch && since.version <= retry.before.version
        }
        // A row that is only gone for now, as in a timeline that loads anew, stays known.
        let (there, stillFailed) = (Set(room.rows.map(\.id)), Set(failed.map(\.id)))
        var next = old.filter { !there.contains($0.key) || stillFailed.contains($0.key) }
        for row in new { next[row.id] = now }
        known = next
        for id in judged.keys { retries[id] = nil }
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

    /// Of one row why it failed, of several their number, those that may have been sent apart.
    init?(id: Int, failed rows: [MessageRow], send: SendAvailability) {
        guard let row = rows.first, case .failed(let error) = row.delivery else { return nil }
        guard rows.count == 1 else {
            let unsure = rows.count(where: \.maybeSent)
            let not = rows.count - unsure
            var texts: [LocalizedText] = []
            if not > 0 { texts.append(L10n.mobile_room_not_sent_count(count: "\(not)")) }
            if unsure > 0 { texts.append(L10n.mobile_room_maybe_sent_count(count: "\(unsure)")) }
            self.init(id: id, texts)
            return
        }
        let lines = SendFailure.lines(error, maybeSent: row.maybeSent, send: send)
        self.init(id: id, lines.text, why: row.maybeSent ? nil : lines.why)
    }

    public func words(_ texts: Texts) -> String {
        let said = self.texts.map(texts.resolve).joined(separator: ", ")
        guard let why else { return said }
        return SpokenRules.about(said, texts.resolve(why))
    }
}
