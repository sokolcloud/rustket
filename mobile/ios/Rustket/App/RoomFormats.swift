import Foundation
import RustketCore
import RustketKit

/// Times and dates in the app's language, with the phone's region, calendar, zone and 12 or 24 hours.
struct RoomFormats: Equatable {
    private let locale: Locale
    /// The same with the region as a part of the language: iOS 26 orders day and month without a year by that alone.
    private let regional: Locale
    private let calendar: Calendar
    private let zone: TimeZone

    /// `phone` and `calendar`: what the phone is set to.
    init(
        _ language: TextLanguage, zone: TimeZone = .current, phone: Locale = .current, calendar: Calendar = .current
    ) {
        var parts = Locale.Components(
            languageCode: Locale.LanguageCode(language.rawValue), script: language == .zh ? .hanSimplified : nil,
            languageRegion: nil)
        parts.region = phone.region
        parts.hourCycle = phone.hourCycle
        locale = Locale(components: parts)
        parts.languageComponents.region = phone.region
        regional = Locale(components: parts)
        self.calendar = calendar
        self.zone = zone
    }

    func time(_ date: Date) -> String { date.formatted(style(time: .shortened)) }

    /// Between the messages of two days.
    func day(_ date: Date, hasYear: Bool) -> String {
        date.formatted(hasYear ? style(date: .long) : style().day().month(.wide).locale(regional))
    }

    /// For the rows of messages.
    var rows: RowFormats { RowFormats(locale: locale, calendar: calendar, zone: zone) }

    /// How the row of a room says when it was last active.
    func row(_ date: Date, now: Date) -> LocalizedText {
        RoomTime(
            zone: zone, time: time, dayMonth: { $0.formatted(style().day().month(.abbreviated)) },
            full: { $0.formatted(style().day().month(.abbreviated).year()) }
        )
        .format(date, now: now)
    }

    /// When the rooms on screen were saved.
    func saved(_ date: Date, now: Date) -> String {
        SavedText.label(
            at: date, now: now, zone: zone, time: time,
            stamp: { $0.formatted(style(date: .abbreviated, time: .shortened)) })
    }

    private func style(
        date: Date.FormatStyle.DateStyle? = nil, time: Date.FormatStyle.TimeStyle? = nil
    ) -> Date.FormatStyle {
        Date.FormatStyle(date: date, time: time, locale: locale, calendar: calendar, timeZone: zone)
    }
}

/// The clock, the zone and the region of the rows' times, and of nothing else.
enum RowClock {
    #if DEBUG
        /// What the phone is set to in a test.
        struct Phone {
            var now: Date
            var zone = TimeZone.gmt
            var region = Locale(identifier: "en_GB")
        }

        nonisolated(unsafe) static var phone: Phone?
    #endif

    static var now: Date {
        #if DEBUG
            if let phone { return phone.now }
            if let now = LaunchOptions.current.now { return now }
        #endif
        return .now
    }

    static var zone: TimeZone {
        #if DEBUG
            if let phone { return phone.zone }
            if LaunchOptions.current.now != nil { return .gmt }
        #endif
        return .current
    }

    /// The phone's region, with 12 or 24 hours.
    static var region: Locale {
        #if DEBUG
            if let phone { return phone.region }
        #endif
        return .current
    }
}

extension AppModel {
    /// Whether the rooms and "My account" say that the sign-in ends with the app.
    var showsSecretsInMemory: Bool {
        #if DEBUG
            if LaunchOptions.current.inMemory { return true }
        #endif
        return lifecycle.secretsInMemory
    }
}
