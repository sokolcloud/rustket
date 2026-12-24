import Foundation

/// The core takes all messages between the oldest and the newest one it was told of for seen.
public enum ReportGap {
    /// Whether telling of `shown` would cover a message that was never on screen: then a new viewing has to
    /// begin. `reported`: what this viewing was told, with the time of each, also when it is gone by now.
    public static func starts(reported: [String: Int64], shown: Set<String>, lines: [TimelineLine]) -> Bool {
        guard !reported.isEmpty, !shown.isEmpty else { return false }
        let messages = lines.filter(\.isMessage)
        let told = messages.indices.filter { reported[messages[$0].id] != nil }
        guard var first = told.first, var last = told.last else { return true }
        for index in messages.indices where shown.contains(messages[index].id) {
            first = min(first, index)
            last = max(last, index)
        }
        let present = Set(told.map { messages[$0].id })
        for (id, time) in reported where !present.contains(id) {
            // It stood somewhere among those of its time.
            if let next = messages.firstIndex(where: { $0.atMs >= time }) { first = min(first, next) }
            if let before = messages.lastIndex(where: { $0.atMs <= time }) { last = max(last, before) }
        }
        return messages[first...last].contains { reported[$0.id] == nil && !shown.contains($0.id) }
    }
}
