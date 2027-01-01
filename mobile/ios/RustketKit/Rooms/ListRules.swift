import Foundation
import RustketCore

/// What the list's area shows.
public enum ListContent: Equatable, Sendable {
    /// The list was computed for another filter than the one asked for.
    case searching
    /// No room yet, and the first load has not finished.
    case loading
    case noRooms, nothingFound, rooms
}

/// Data saved on this device is on screen. `time`: when it was saved, as shown.
public struct SavedLine: Equatable, Sendable {
    public let time: String?

    public init(time: String?) {
        self.time = time
    }
}

/// What can stand above the rooms.
public enum HeadPart: Hashable, Sendable { case strip, encryption, secrets }

public enum ListRules {
    /// `wanted`: the filter the screen asks for, compared trimmed as the core filters.
    static func content(_ view: RoomListView, wanted: String) -> ListContent {
        let wanted = SpokenRules.said(wanted)
        if SpokenRules.said(view.filter) != wanted { return .searching }
        if view.revision == 0 { return wanted == nil ? .loading : .searching }
        if view.roomCount > 0 { return .rooms }
        if wanted != nil { return .nothingFound }
        return view.loaded ? .noRooms : .loading
    }

    /// How long a state that usually passes in a moment must last before the strip shows it.
    static let quiet = Duration.seconds(2)

    /// Every return from the background goes through a suspension, a connection being made and maybe a
    /// first reconnect, and a start through saved data while online: these wait. The rest shows at once.
    static func stripDelay(_ state: AccountSnapshot) -> Duration {
        if case .retrying = state.sync { return .zero }
        if state.phase == .suspended { return quiet }
        switch state.connection {
        case .connecting: return quiet
        case .reconnecting(let attempt, _, _): return attempt <= 1 ? quiet : .zero
        case .online: return state.savedData == nil ? .zero : quiet
        case .offline, .failed: return .zero
        }
    }

    /// Empty while the session is online with nothing saved on screen and no sync that failed. While it
    /// connects, saved data takes the place of the connection's line.
    static func strip(_ state: AccountSnapshot, elapsedMs: Int64, saved: SavedLine?) -> [StatusLine] {
        var lines: [StatusLine] = []
        let suspended = state.phase == .suspended
        let connects = !suspended && (state.connection == .connecting || state.connection == .online)
        if let saved, connects {
            lines.append(SavedText.updating(saved))
        } else if suspended || state.connection != .online {
            lines.append(state.connection.line(suspended: suspended, elapsedMs: elapsedMs))
            if let saved { lines.append(SavedText.saved(saved)) }
        }
        if case .retrying = state.sync,
            let line = state.sync.line(online: state.connection == .online, elapsedMs: elapsedMs)
        {
            lines.append(line)
        }
        return lines
    }

    /// What stands at the top of the area, first to last. The strip only at accessibility sizes (`large`):
    /// otherwise it is an inset above the list.
    public static func head(memoryOnly: Bool, strip: Bool, encryption: Bool, large: Bool) -> [HeadPart] {
        (strip && large ? [.strip] : []) + (encryption ? [.encryption] : []) + (memoryOnly ? [.secrets] : [])
    }
}

public enum SavedText {
    /// When saved data was written: the time alone today, with its date on another day.
    public static func label(
        at: Date, now: Date, zone: TimeZone, time: (Date) -> String, stamp: (Date) -> String
    ) -> String {
        Days(zone).between(at, now) == 0 ? time(at) : stamp(at)
    }

    /// While the account connects or makes its first load.
    static func updating(_ line: SavedLine) -> StatusLine {
        plain(line.time.map { L10n.cache_updating_from(time: $0) } ?? L10n.cache_updating)
    }

    /// While the account cannot connect: under the connection's line.
    static func saved(_ line: SavedLine) -> StatusLine {
        plain(line.time.map { L10n.mobile_cache_saved_from(time: $0) } ?? L10n.mobile_cache_saved)
    }

    private static func plain(_ text: LocalizedText) -> StatusLine {
        StatusLine(text: text, detail: nil, retry: false)
    }
}
