import RustketCore

/// Rows of authors whom the reader ignores or blocked.
public enum CollapseRules {
    /// Why the row is collapsed until the reader shows it; a system message never is.
    static func collapsed(_ row: MessageRow) -> Collapsed? {
        if case .system = row.body { return nil }
        return row.collapsed
    }

    static func line(_ collapsed: Collapsed) -> LocalizedText {
        switch collapsed {
        case .ignoredAuthor: return L10n.room_timeline_message_ignored
        case .blockedAuthor: return L10n.moderation_message_blocked
        }
    }

    /// What is drawn below the author: nothing of the message. That it was not sent is not of the message.
    static func parts(_ collapsed: Collapsed, failed: FailedLine?, texts: Texts) -> [RowPart] {
        let line = CollapsedLine(
            text: texts.resolve(line(collapsed)), show: texts.resolve(L10n.mobile_room_show_message))
        return [.collapsed(line)] + (failed.map { [.failed($0)] } ?? [])
    }
}
