import RustketCore

/// A message that the person has discarded or deleted, until the list has let go of it. What VoiceOver stood on is gone
/// then: it goes to the next message, never to the field, whose keyboard nobody has asked for.
public struct DiscardedLine: Unprinted {
    public enum Next: Equatable, Sendable, Unprinted {
        /// Its line is still there.
        case notYet
        /// It stays, since it was sent before the tap, or there is no other message.
        case nowhere
        case line(String)
    }

    public let line: String
    /// Nil: its line may change before it goes.
    private let revision: UInt64?

    public init(_ row: RowValue) {
        line = TimelineLines.id(ofMessage: row.id)
        revision = row.revision
    }

    /// Its deletion was asked for: the server takes its time, and somebody may react to it meanwhile.
    public init(deleted id: String) {
        line = TimelineLines.id(ofMessage: id)
        revision = nil
    }

    /// The message below it, else the one above.
    public func next(from old: [TimelineLine], to new: [TimelineLine]) -> Next {
        if let there = new.first(where: { $0.id == line }) {
            return revision == nil || there.revision == revision ? .notYet : .nowhere
        }
        guard let index = old.firstIndex(where: { $0.id == line }) else { return .nowhere }
        let left = Set(new.lazy.filter(\.isMessage).map(\.id))
        let next =
            old[index...].first { left.contains($0.id) } ?? old[..<index].last { left.contains($0.id) }
        return next.map { .line($0.id) } ?? .nowhere
    }
}
