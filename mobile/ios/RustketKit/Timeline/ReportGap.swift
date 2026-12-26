import Foundation

/// The core takes all messages between the oldest and the newest one it was told of for seen. With another number of
/// the viewing it can have dropped what it was told or kept it, so it counts from some number on that nobody here knows.
public enum ReportGap {
    /// A message that the core was told of: its time, and with which number last, counted from the app's own last
    /// `setVisible(true)` or `renewViewing()`.
    public struct Told: Sendable {
        let atMs: Int64
        let turn: Int

        public init(atMs: Int64, turn: Int) {
            self.atMs = atMs
            self.turn = turn
        }
    }

    /// Whether telling of `shown` in this turn could cover a message that was not on screen since the core counts:
    /// one between two others that were both told of later than it. Then a new viewing has to begin. `reported`: all
    /// it was told of, also what is gone by now.
    public static func starts(reported: [String: Told], shown: Set<String>, turn: Int, lines: [TimelineLine]) -> Bool {
        guard !reported.isEmpty, !shown.isEmpty else { return false }
        let messages = lines.filter(\.isMessage)
        // Never told: 0.
        let turns: [Int] = messages.map { shown.contains($0.id) ? turn : reported[$0.id]?.turn ?? 0 }
        let present = Set(messages.lazy.map(\.id))
        let gone: [Told] = reported.filter { !present.contains($0.key) }.values.sorted { $0.atMs < $1.atMs }
        guard gone.count < reported.count else { return true }
        // What is gone stood somewhere among those of its time.
        var above: [Int] = []
        above.reserveCapacity(messages.count)
        var highest = 0
        var next = 0
        for (index, message) in messages.enumerated() {
            while next < gone.count, gone[next].atMs <= message.atMs {
                highest = max(highest, gone[next].turn)
                next += 1
            }
            above.append(highest)
            highest = max(highest, turns[index])
        }
        highest = 0
        next = gone.count - 1
        for (index, message) in messages.enumerated().reversed() {
            while next >= 0, gone[next].atMs >= message.atMs {
                highest = max(highest, gone[next].turn)
                next -= 1
            }
            if turns[index] < min(above[index], highest) { return true }
            highest = max(highest, turns[index])
        }
        return false
    }
}
