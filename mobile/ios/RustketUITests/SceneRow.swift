import Foundation

/// The rows of the mock's scene `rooms` in the order of the list, and how each is read at `Walk.monday`.
struct SceneRow {
    enum Preview {
        case none, encrypted
        /// Of a direct message: nobody is named.
        case text(String)
        case of(String, String)
        case own(String)
        case file(String, String)
        case fileOf(String, String)
        case joined(String, String)
    }

    let id: String
    let name: String
    /// Keys of the texts.
    let kind: String
    var presence: String?
    var marks: [String] = []
    let at: String
    let preview: Preview
    var unread = 0
    /// What the colour of the number says, or that there is something unread without one.
    var mention: String?

    private static let channel = "create_room.kind_channel"
    private static let group = "admin.rooms.t_private"
    private static let direct = "create_room.kind_dm"
    private static let favorite = "mobile.room_mark.favorite"
    private static let muted = "mobile.room_mark.muted"
    private static let me = "mobile.room_mark.mention"

    static let sections: [(id: String, title: String, rows: [SceneRow])] = [
        (
            "favorites", "sidebar.favorites",
            [
                SceneRow(
                    id: "demo-engineering", name: "engineering", kind: channel, marks: [favorite],
                    at: "2026-12-21T09:41:00Z",
                    preview: .of(
                        "Sam Okafor", "Heads-up: the staging database is in maintenance tonight at 22:00 UTC.")),
                SceneRow(
                    id: "demo-dm-sam", name: "Sam Okafor", kind: direct, presence: "status_menu.away",
                    marks: [favorite], at: "2026-12-18T14:20:00Z", preview: .file("preview.image", "whiteboard.png")),
            ]
        ),
        (
            "teams", "sidebar.teams",
            [
                SceneRow(
                    id: "demo-mobile", name: "Mobile", kind: "teams.team", at: "2026-12-17T14:00:00Z",
                    preview: .fileOf("Priya Raman", "roadmap.pdf")),
                SceneRow(
                    id: "demo-board", name: "Board", kind: "mobile.room_kind.private_team", at: "2026-12-16T10:00:00Z",
                    preview: .own("The agenda is in the calendar")),
            ]
        ),
        (
            "discussions", "sidebar.discussions",
            [
                SceneRow(
                    id: "demo-thread-panel", name: "Thread panel: one pane or two?",
                    kind: "create_room.kind_discussion", at: "2026-12-21T07:30:00Z",
                    preview: .of("Inês Duarte", "Two panes from 900 px on, one below"), unread: 2,
                    mention: "mobile.room_mark.thread")
            ]
        ),
        (
            "channels", "sidebar.channels",
            [
                SceneRow(
                    id: "demo-design", name: "design", kind: channel, at: "2026-12-21T09:32:00Z",
                    preview: .of("Inês Duarte", "Love the outline weight. Can we get a 16 px variant?"),
                    mention: "mobile.room_mark.unread"),
                SceneRow(
                    id: "demo-releases", name: "releases", kind: channel, at: "2026-12-21T09:15:00Z",
                    preview: .of("Leo Fischer", "@maya the changelog is ready for review"), unread: 1, mention: me),
                SceneRow(
                    id: "demo-announcements", name: "announcements", kind: channel, at: "2026-12-21T09:05:00Z",
                    preview: .of("Priya Raman", "@all the office closes at 15:00 on Thursday"), unread: 1,
                    mention: "mobile.room_mark.group_mention"),
                SceneRow(
                    id: "demo-build-log", name: "build-log", kind: channel, at: "2026-12-21T08:00:00Z",
                    preview: .of("Leo Fischer", "Nightly build: green")),
                SceneRow(
                    id: "demo-random", name: "random", kind: channel, marks: [muted], at: "2026-12-20T11:50:00Z",
                    preview: .of("Tomás Novak", "Count me in")),
                SceneRow(
                    id: "demo-support", name: "support", kind: channel, marks: [muted], at: "2026-12-20T10:00:00Z",
                    preview: .of("Sam Okafor", "@maya two customers ask about the export"), unread: 2, mention: me),
                SceneRow(
                    id: "demo-quiet-corner", name: "quiet-corner", kind: channel, at: "2026-12-01T08:00:00Z",
                    preview: .none),
            ]
        ),
        (
            "private_groups", "sidebar.private_groups",
            [
                SceneRow(
                    id: "demo-platform-team", name: "platform-team", kind: group, marks: ["room_panel.encrypted"],
                    at: "2026-12-20T15:20:00Z", preview: .encrypted),
                SceneRow(
                    id: "demo-offsite", name: "offsite", kind: group, marks: ["mobile.room_mark.invited"],
                    at: "2026-12-01T08:00:00Z", preview: .none, unread: 1, mention: me),
            ]
        ),
        (
            "direct_messages", "sidebar.direct_messages",
            [
                SceneRow(
                    id: "demo-dm-priya", name: "Priya Raman", kind: direct, presence: "status_menu.online",
                    at: "2026-12-21T11:20:00Z", preview: .text("Can you look at the new icons?"), unread: 2),
                SceneRow(
                    id: "demo-dm-leo", name: "Leo Fischer", kind: direct, presence: "status_menu.busy",
                    at: "2026-12-19T16:05:00Z", preview: .text("Got a minute to pair on the thread panel?")),
                SceneRow(
                    id: "demo-dm-tomas", name: "Tomás Novak", kind: direct, presence: "room_panel.status_offline",
                    at: "2026-12-03T15:45:00Z", preview: .file("preview.audio", "Audio record.mp3")),
                SceneRow(
                    id: "demo-dm-leo-priya", name: "Leo Fischer, Priya Raman", kind: "mobile.room_kind.group_direct",
                    at: "2025-11-30T09:00:00Z", preview: .joined("Leo Fischer", "leo")),
            ]
        ),
    ]
}

extension Walk {
    /// The clock of the rows' times in the walks of the rooms.
    static let monday = "2026-12-21T12:00:00Z"
    /// The time that a message of the walks shows: one minute before.
    static let newest = "2026-12-21T11:59:00Z"

    /// `RowRules.spoken` over again, from the texts and not from the app's code.
    func spoken(_ row: SceneRow) throws -> (label: String, value: String) {
        var label = try [row.presence, row.kind].compactMap { $0 }.map { try words($0) }
        label.append(row.name)
        label += try row.marks.map { try words($0) }
        label.append(try time(row.at))
        if let preview = try preview(row.preview) { label.append(preview) }
        var value: [String] = []
        if row.unread > 0 { value.append(try words("sidebar.rc_unread", count: row.unread)) }
        if let mention = row.mention { value.append(try words(mention)) }
        return (label.joined(separator: ", "), value.joined(separator: ", "))
    }

    private func preview(_ preview: SceneRow.Preview) throws -> String? {
        func by(_ author: String, _ text: String) throws -> String {
            try words("preview.author", ["author": author, "text": text])
        }
        func file(_ kind: String, _ name: String) throws -> String {
            try words("mobile.preview.named", ["label": words(kind), "name": name])
        }
        switch preview {
        case .none: return nil
        case .encrypted: return try by("Tomás Novak", words("preview.encrypted"))
        case .text(let text): return text
        case .of(let author, let text): return try by(author, text)
        case .own(let text): return try words("preview.you", ["text": text])
        case .file(let kind, let name): return try file(kind, name)
        case .fileOf(let author, let name): return try by(author, file("preview.file", name))
        case .joined(let author, let who): return try by(author, words("preview.system.uj", ["text": who]))
        }
    }

    /// As at `monday`: the time today, "Yesterday", the weekday, the day, the day with its year.
    private func time(_ at: String) throws -> String {
        let at = try Date(at, strategy: .iso8601)
        let style = Date.FormatStyle(locale: locale, calendar: locale.calendar, timeZone: .gmt)
        var gregorian = Calendar(identifier: .gregorian)
        gregorian.timeZone = .gmt
        let today = try gregorian.startOfDay(for: Date(Self.monday, strategy: .iso8601))
        switch gregorian.dateComponents([.day], from: gregorian.startOfDay(for: at), to: today).day ?? 0 {
        case 0:
            let short = Date.FormatStyle(
                date: .omitted, time: .shortened, locale: locale, calendar: locale.calendar, timeZone: .gmt)
            return at.formatted(short)
        case 1: return try words("app.yesterday")
        // Monday is 0.
        case 2...6: return try words("app.weekday_\((gregorian.component(.weekday, from: at) + 5) % 7)")
        default:
            let sameYear = gregorian.isDate(at, equalTo: today, toGranularity: .year)
            let day = style.day().month(.abbreviated)
            return at.formatted(sameYear ? day : day.year())
        }
    }
}
