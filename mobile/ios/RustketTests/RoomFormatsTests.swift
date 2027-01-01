import RustketCore
import RustketKit
import XCTest

@testable import RustketApp

/// Times and dates of the rooms, in each language and with both clocks of the phone.
final class RoomFormatsTests: XCTestCase {
    /// Monday, 21 December 2026, 15:05 UTC.
    private let now = Date(timeIntervalSince1970: 1_797_865_500)
    private let day: TimeInterval = 86400

    private func formats(_ language: TextLanguage, _ clock: Locale.HourCycle) -> RoomFormats {
        var phone = Locale.Components(languageCode: .english)
        phone.region = .unitedStates
        phone.hourCycle = clock
        return RoomFormats(
            language, zone: .gmt, phone: Locale(components: phone), calendar: Calendar(identifier: .gregorian))
    }

    /// The text that a row gives to the language's own words.
    private func text(_ language: TextLanguage, _ clock: Locale.HourCycle, before: TimeInterval) -> String {
        let text = formats(language, clock).row(now.addingTimeInterval(-before), now: now)
        return Texts(directory: KitFiles.strings, language: language) { _ in }.resolve(text)
    }

    func testTheTimeFollowsThePhonesClock() {
        for language in TextLanguage.allCases {
            let long = text(language, .zeroToTwentyThree, before: 0)
            XCTAssertTrue(long.contains("15:05"), "\(language): \(long)")
            let short = text(language, .oneToTwelve, before: 0)
            XCTAssertTrue(short.contains("3:05") && !short.contains("15:05"), "\(language): \(short)")
        }
    }

    func testTheDatesOfOlderRooms() {
        for language in TextLanguage.allCases {
            let year = text(language, .zeroToTwentyThree, before: 30 * day)
            XCTAssertTrue(year.contains("21") && !year.contains("2026"), "\(language): \(year)")
            let older = text(language, .zeroToTwentyThree, before: 365 * day)
            XCTAssertTrue(older.contains("21") && older.contains("2025"), "\(language): \(older)")
            for text in [year, older] { XCTAssertFalse(text.contains(":"), "\(language): \(text)") }
        }
        XCTAssertTrue(text(.ru, .zeroToTwentyThree, before: 30 * day).contains("нояб"))
    }

    func testADayHasItsYearOnlyWhenAsked() {
        let words: [TextLanguage: [String]] = [
            .en: ["December 21", "December 21, 2026"], .ru: ["21 декабря", "21 декабря 2026 г."],
            .es: ["21 de diciembre", "21 de diciembre de 2026"], .th: ["21 ธันวาคม", "21 ธันวาคม 2026"],
            .zh: ["12月21日", "2026年12月21日"],
        ]
        for language in TextLanguage.allCases {
            let formats = formats(language, .zeroToTwentyThree)
            let days = [false, true].map {
                formats.day(now, hasYear: $0).split(whereSeparator: \.isWhitespace).joined(separator: " ")
            }
            XCTAssertEqual(days, words[language], "\(language)")
        }
        let british = RoomFormats(
            .en, zone: .gmt, phone: Locale(identifier: "en_GB"), calendar: Calendar(identifier: .gregorian))
        XCTAssertEqual(british.day(now, hasYear: false), "21 December")
        // The day and the month are those of the phone's calendar.
        let hebrew = RoomFormats(
            .en, zone: .gmt, phone: Locale(identifier: "en_GB"), calendar: Calendar(identifier: .hebrew))
        XCTAssertEqual(hebrew.day(now, hasYear: false), "11 Tevet")
    }

    func testSavedRoomsOfAnotherDayHaveTheirDate() {
        for language in TextLanguage.allCases {
            let formats = formats(language, .zeroToTwentyThree)
            XCTAssertEqual(formats.saved(now, now: now), formats.time(now))
            let old = formats.saved(now.addingTimeInterval(-day), now: now)
            XCTAssertTrue(old.contains("20") && old.contains("15:05"), "\(language): \(old)")
        }
    }

    func testTheSecondsLeftInTheBackground() {
        XCTAssertEqual(BackgroundTime.words(27.9), "27 s")
        XCTAssertEqual(BackgroundTime.words(-1), "0 s")
        XCTAssertEqual(BackgroundTime.words(.greatestFiniteMagnitude), "unlimited")
        XCTAssertEqual(BackgroundTime.words(.infinity), "unlimited")
    }

    func testTheSwitchesOfTheRooms() {
        let none = LaunchOptions([:])
        XCTAssertNil(none.now)
        XCTAssertFalse(none.inMemory)
        let options = LaunchOptions(["RUSTKET_UI_NOW": "2026-12-21T15:05:00Z", "RUSTKET_UI_MEMORY": "1"])
        XCTAssertEqual(options.now, now)
        XCTAssertTrue(options.inMemory)
    }
}
