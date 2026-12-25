import RustketCore

/// A message that the person has discarded, until the list has let go of it. What VoiceOver stood on is gone then: it
/// goes to the next message, never to the field, whose keyboard nobody has asked for.
public struct DiscardedLine: Unprinted {
    public enum Next: Equatable, Sendable, Unprinted {
        /// Its line is still there.
        case notYet
        /// It stays, since it was sent before the tap, or there is no other message.
        case nowhere
        case line(String)
    }

    private let line: String
    private let revision: UInt64

    public init(_ row: RowValue) {
        line = TimelineLines.id(ofMessage: row.id)
        revision = row.revision
    }

    /// The message below it, else the one above.
    public func next(from old: [TimelineLine], to new: [TimelineLine]) -> Next {
        if let there = new.first(where: { $0.id == line }) { return there.revision == revision ? .notYet : .nowhere }
        guard let index = old.firstIndex(where: { $0.id == line }) else { return .nowhere }
        let left = Set(new.lazy.filter(\.isMessage).map(\.id))
        let next =
            old[index...].first { left.contains($0.id) } ?? old[..<index].last { left.contains($0.id) }
        return next.map { .line($0.id) } ?? .nowhere
    }
}
