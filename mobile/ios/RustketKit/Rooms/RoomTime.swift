import Foundation
import RustketCore

/// When a room was last active: the time today, "Yesterday", the weekday within a week, the day and
/// month this year, the full date before. The closures format in the app's language.
public struct RoomTime {
    private let days: Days
    private let time: (Date) -> String
    private let dayMonth: (Date) -> String
    private let full: (Date) -> String

    public init(
        zone: TimeZone, time: @escaping (Date) -> String, dayMonth: @escaping (Date) -> String,
        full: @escaping (Date) -> String
    ) {
        days = Days(zone)
        self.time = time
        self.dayMonth = dayMonth
        self.full = full
    }

    public func format(_ at: Date, now: Date) -> LocalizedText {
        switch days.between(at, now) {
        case ...0: return L10n.mobile_text(text: time(at))
        case 1: return L10n.app_yesterday
        case 2...6: return Self.weekdays[days.weekday(at)]
        default: return L10n.mobile_text(text: days.year(at) == days.year(now) ? dayMonth(at) : full(at))
        }
    }

    private static let weekdays = [
        L10n.app_weekday_0, L10n.app_weekday_1, L10n.app_weekday_2, L10n.app_weekday_3, L10n.app_weekday_4,
        L10n.app_weekday_5, L10n.app_weekday_6,
    ]
}

/// The days of the Gregorian calendar in a zone, whatever calendar the phone is set to.
struct Days {
    private let local: Calendar
    private let utc: Calendar

    init(_ zone: TimeZone) {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = zone
        local = calendar
        calendar.timeZone = .gmt
        utc = calendar
    }

    /// From the date of `from` to that of `to`. Counted in UTC, where every day has 24 hours: in a zone a
    /// day may begin at one o'clock.
    func between(_ from: Date, _ to: Date) -> Int {
        guard let from = date(from), let to = date(to) else { return 0 }
        return utc.dateComponents([.day], from: from, to: to).day ?? 0
    }

    /// Monday is 0.
    func weekday(_ at: Date) -> Int { (local.component(.weekday, from: at) + 5) % 7 }

    func year(_ at: Date) -> Int { local.component(.year, from: at) }

    private func date(_ at: Date) -> Date? {
        utc.date(from: local.dateComponents([.era, .year, .month, .day], from: at))
    }
}
