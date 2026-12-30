import RustketCore

/// What is reported to the workspace's moderators.
enum ReportAbout: Equatable, Sendable, Unprinted {
    case message(String)
    /// Of this message.
    case author(String, name: String)
    case person(String, name: String)

    /// An account is named by its user name: what is shown beside it can be anybody's.
    static func author(of row: MessageRow?, _ message: String) -> ReportAbout {
        .author(message, name: name(row?.author.username, row?.author.name ?? ""))
    }

    static func person(_ card: UserCard) -> ReportAbout { .person(card.userId, name: name(card.username, card.name)) }

    private static func name(_ username: String?, _ name: String) -> String {
        username.flatMap { FieldRules.trimmed($0).isEmpty ? nil : $0 } ?? name
    }

    var isMessage: Bool { if case .message = self { true } else { false } }
    /// It goes by the handle of the message's room.
    var isOfRoom: Bool { if case .person = self { false } else { true } }
}

/// What the sheet says of the last try.
public struct ReportLine: Equatable, Sendable, Unprinted {
    public let text: LocalizedText
    /// The report may have been sent all the same.
    public let isUnsure: Bool
}

struct ReportEnd: Equatable, Sendable, Unprinted {
    let line: ReportLine
    /// It was sent: the sheet goes, and its text with it.
    let closes: Bool
    /// Told when the sheet had gone before.
    let later: LocalizedText
}

enum ReportRules {
    /// In Unicode scalars, as all that is counted here.
    static let most = Int(reportMaxChars())
    static let leftFrom = 100

    static func title(_ about: ReportAbout) -> LocalizedText {
        switch about {
        case .message: return L10n.room_timeline_report_title
        case .author(_, let name), .person(_, let name):
            return FieldRules.trimmed(name).isEmpty
                ? L10n.moderation_act_report_user : L10n.moderation_report_user_title(user: name)
        }
    }

    static func body(_ about: ReportAbout) -> LocalizedText {
        about.isMessage ? L10n.room_timeline_report_body : L10n.moderation_report_user_body
    }

    /// `sendable`: the text was one that the core takes.
    static func end(_ about: ReportAbout, _ error: (any Error)?, sendable: Bool) -> ReportEnd {
        guard let error else {
            let done = about.isMessage ? L10n.room_timeline_reported : L10n.moderation_user_reported
            return ReportEnd(line: ReportLine(text: done, isUnsure: false), closes: true, later: done)
        }
        if ChangeFailure.mayHaveHappened(error) { return kept(L10n.mobile_report_maybe_sent, isUnsure: true) }
        switch (error as? FfiError)?.info().kind {
        // The text went with the sheet.
        case .notConnected: return kept(L10n.mobile_report_not_connected, later: L10n.mobile_report_not_sent_offline)
        case .invalidArgument: return kept(sendable ? L10n.mobile_report_in_flight : L10n.mobile_report_write_first)
        case .unknownRoom: return kept(failed(about, L10n.mobile_room_closed_gone))
        default: return kept(failed(about, Sentences.inRoom(error)))
        }
    }

    private static func failed(_ about: ReportAbout, _ why: LocalizedText) -> LocalizedText {
        L10n.mobile_report_failed_why(
            failed: about.isMessage ? L10n.room_timeline_report_failed : L10n.moderation_report_user_failed, why: why)
    }

    private static func kept(_ text: LocalizedText, isUnsure: Bool = false, later: LocalizedText? = nil) -> ReportEnd {
        ReportEnd(line: ReportLine(text: text, isUnsure: isUnsure), closes: false, later: later ?? text)
    }

    static func sendable(_ text: String, most: Int) -> Bool {
        let words = FieldRules.trimmed(text)
        return !words.isEmpty && words.unicodeScalars.count <= most
    }

    /// How many are left; nil while there are enough.
    static func left(_ text: String, most: Int) -> Int? {
        let left = max(0, most - text.unicodeScalars.count)
        return left > leftFrom ? nil : left
    }

    /// The field after an edit: what came is cut, never within what a person sees as one character, and the rest stays
    /// whole. `cursor`: where it stands then, in UTF-16 units; nil: nothing was cut.
    static func fitted(_ old: String, _ new: String, most: Int) -> (text: String, cursor: Int?) {
        let (before, now) = (Array(old.unicodeScalars), Array(new.unicodeScalars))
        guard now.count > most else { return (new, nil) }
        let shorter = min(before.count, now.count)
        var front = 0
        while front < shorter, before[front] == now[front] { front += 1 }
        var back = 0
        while back < shorter - front, before[before.count - 1 - back] == now[now.count - 1 - back] { back += 1 }
        // One that was too long before is cut at its end.
        if front + back > most { (front, back) = (0, 0) }
        let kept = max(front, whole(new, most - back))
        let start = string(now[..<kept])
        return (start + string(now[(now.count - back)...]), start.utf16.count)
    }

    /// So many scalars of `text`, or a few less where a character would be parted.
    private static func whole(_ text: String, _ count: Int) -> Int {
        let scalars = text.unicodeScalars
        let end = scalars.index(scalars.startIndex, offsetBy: count)
        if String.Index(end, within: text) != nil { return count }
        return text[..<end].dropLast().unicodeScalars.count
    }

    private static func string(_ scalars: ArraySlice<Unicode.Scalar>) -> String {
        var text = String.UnicodeScalarView()
        text.append(contentsOf: scalars)
        return String(text)
    }
}
