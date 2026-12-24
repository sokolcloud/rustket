import RustketCore

/// Every word that a server put into some timelines, found through the records' members: a new member of the
/// facade is looked at too.
struct TimelineWords {
    /// Ids and addresses.
    private(set) var ids: Set<String> = []
    /// Names and texts.
    private(set) var texts: Set<String> = []

    /// Shorter ones stand in any text.
    private static let least = 5
    private static let idLabels: Set<String> = [
        "id", "userId", "username", "tmid", "avatarUrl", "url", "messageId", "callId", "link", "imageUrl", "rid",
    ]

    init(_ timelines: [TimelineSnapshot]) {
        var seen: Set<UInt64> = []
        for timeline in timelines {
            add(timeline.rid, label: "rid")
            add(timeline.header.name, label: "name")
            for row in timeline.rows where seen.insert(row.revision).inserted { walk(row, label: "") }
        }
    }

    private mutating func walk(_ value: Any, label: String) {
        if let text = value as? String { return add(text, label: label) }
        // Of a text of the app only the values are the server's.
        if let text = value as? LocalizedText {
            for arg in text.args { walk(arg, label: "text") }
            return
        }
        for child in Mirror(reflecting: value).children { walk(child.value, label: child.label ?? label) }
    }

    private mutating func add(_ text: String, label: String) {
        // The name of an argument, of an emoji.
        guard text.count >= Self.least, !["key", "language", "emoji"].contains(label) else { return }
        if Self.idLabels.contains(label) { ids.insert(text) } else { texts.insert(text) }
    }
}
