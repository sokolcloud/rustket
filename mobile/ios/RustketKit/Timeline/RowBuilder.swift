import Foundation
import RustketCore

/// How the times and texts of a timeline are written, given by its screen.
public struct TimelineSetting: Sendable {
    let zone: TimeZone
    let now: @Sendable () -> Date
    let rows: @Sendable (RoomHeader) -> RowContext

    /// `now`: the clock that says which day is today. `rows`: runs off the main actor for each timeline.
    public init(
        zone: TimeZone, now: @escaping @Sendable () -> Date, rows: @escaping @Sendable (RoomHeader) -> RowContext
    ) {
        self.zone = zone
        self.now = now
        self.rows = rows
    }
}

/// Makes the rows of one room off the main actor and keeps those that did not change.
actor RowBuilder {
    private var context: RowContext?
    /// Counts the contexts: with another one every row may have another height at the same revision.
    private var generation = 0
    private(set) var rows: [String: RowValue] = [:]

    /// `header`: as it is drawn (`HeldRoom`); `keys`: of the account, the last ones that were not loading; `sealed`: as of
    /// `OutLine`.
    func build(
        _ snapshot: TimelineSnapshot, header: RoomHeader? = nil, keys: Encryption = .off, sealed: Set<String> = [],
        divider: String?, in setting: TimelineSetting
    ) -> TimelineLines {
        var context = setting.rows(header ?? snapshot.header)
        (context.keys, context.sealed) = (keys, sealed)
        context.isInThread = snapshot.thread != nil
        let messages = snapshot.messages
        if context != self.context {
            self.context = context
            generation += 1
            rows = [:]
        }
        var next: [String: RowValue] = [:]
        next.reserveCapacity(messages.count)
        for row in messages where next[row.id] == nil {
            let known = rows[row.id].flatMap { $0.revision == row.revision ? $0 : nil }
            next[row.id] = known ?? RowValue(row, in: context)
        }
        rows = next
        var lines = TimelineLines.of(
            snapshot.rows, divider: snapshot.thread == nil ? divider : nil, zone: setting.zone, now: setting.now(),
            years: context.formats.calendar, look: TimelineLine.look(ofRows: generation), values: next,
            parent: snapshot.thread?.parent, instead: ThreadParent.of(snapshot))
        lines.loaded = LoadedRows(messages)
        return lines
    }
}

extension RowBuilder: CustomReflectable {
    /// `dump` would print the messages.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
