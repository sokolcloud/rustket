import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// The resolver over language files of the test's own (`GeneratedTextsTests` reads the real ones).
final class TextsTests: XCTestCase {
    private var directory: URL!
    private var logs: FakeLog!

    override func setUpWithError() throws {
        directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("rustket-texts-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        logs = FakeLog()
        try write(
            "ru", rule: "east_slavic",
            texts: [
                // A translation that puts the arguments the other way round.
                "preview.author": "%{text} — пишет %{author}",
                "preview.you": "Вы: %{text}",
                "preview.file": "Файл",
                "mobile.preview.named": "%{label}: %{name}",
                "typing.typing_many": "%{names} печатают…",
                "percent": "100% готово, %s %1$s %%",
                "unclosed": "%{text} и %{text",
                "marked": "%{text}\u{0E31}!",
            ],
            plurals: [
                "typing.and_others": [
                    "one": "%{first} и ещё %{count} участник",
                    "few": "%{first} и ещё %{count} участника",
                    "many": "%{first} и ещё %{count} участников",
                ],
                "halved": ["one": "один"],
            ])
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: directory)
    }

    private func write(
        _ language: String, rule: String, texts: [String: String], plurals: [String: [String: String]] = [:]
    ) throws {
        let file: [String: Any] = [
            "generated": "by the test", "language": language, "plural": rule, "texts": texts, "plurals": plurals,
        ]
        try JSONSerialization.data(withJSONObject: file)
            .write(to: directory.appendingPathComponent("\(language).json"))
    }

    private func russian() -> Texts {
        let logs = logs!
        return Texts(directory: directory, language: .ru) { logs.write($0) }
    }

    private func text(_ key: String, _ args: TextArg...) -> LocalizedText {
        LocalizedText(key: key, args: args)
    }

    private func arg(_ name: String, _ value: String) -> TextArg { TextArg(name: name, value: .text(value: value)) }

    private func arg(_ name: String, _ value: LocalizedText) -> TextArg {
        TextArg(name: name, value: .localized(value: value))
    }

    private func count(_ value: Int64, _ name: String = "count") -> TextArg {
        TextArg(name: name, value: .count(value: value))
    }

    func testArgumentsGoByNameInTheTranslationsOrder() {
        let author = text("preview.author", arg("author", "bob"), arg("text", "привет"))
        XCTAssertEqual(russian().resolve(author), "привет — пишет bob")
        XCTAssertEqual(logs.lines, [])
    }

    func testACountPicksTheRussianFormAndPrintsAsANumber() {
        let expected: [(Int64, String)] = [
            (0, "участников"), (1, "участник"), (2, "участника"), (5, "участников"), (11, "участников"),
            (21, "участник"), (22, "участника"), (25, "участников"), (101, "участник"), (111, "участников"),
            (112, "участников"), (1004, "участника"),
            // Beyond 32 bits.
            (5_000_000_021, "участник"), (.max, "участников"),
            // A negative count (never sent) goes by its absolute value.
            (-1, "участник"), (-2, "участника"), (.min, "участников"),
        ]
        let texts = russian()
        for (number, word) in expected {
            let shown = texts.resolve(text("typing.and_others", arg("first", "alice"), count(number)))
            XCTAssertEqual(shown, "alice и ещё \(number) \(word)")
        }
        XCTAssertEqual(logs.lines, [])
    }

    func testTheOtherRulesOfAPluralGroup() {
        XCTAssertEqual([0, 1, 2, 21, -1].map(PluralRule.oneOther.form), [.many, .one, .many, .many, .one])
        XCTAssertEqual([0, 1, 2].map(PluralRule.none.form), [.many, .many, .many])
    }

    func testANestedTextIsResolvedFirst() {
        let named = text("mobile.preview.named", arg("label", text("preview.file")), arg("name", "plan.pdf"))
        let you = text("preview.you", arg("text", named))
        let texts = russian()
        XCTAssertEqual(texts.resolve(you), "Вы: Файл: plan.pdf")
        XCTAssertEqual(texts.resolve(TextLabel.localized(text: you)), "Вы: Файл: plan.pdf")
    }

    func testInsertedTextComesOutLiterally() {
        let tricky = "100% %s %1$s %d %{text} %{author} %{x} %% \\ ' \" <b>"
        let texts = russian()
        XCTAssertEqual(texts.resolve(TextLabel.verbatim(text: tricky)), tricky)
        let author = text("preview.author", arg("author", tricky), arg("text", tricky))
        XCTAssertEqual(texts.resolve(author), "\(tricky) — пишет \(tricky)")
        XCTAssertEqual(logs.lines, [])
    }

    func testOnlyAClosedNameIsAPlaceholder() {
        let texts = russian()
        XCTAssertEqual(texts.resolve(text("percent")), "100% готово, %s %1$s %%")
        XCTAssertEqual(texts.resolve(text("unclosed", arg("text", "a"))), "a и %{text")
        // A combining mark after the brace does not hide it.
        XCTAssertEqual(texts.resolve(text("marked", arg("text", "a"))), "a\u{0E31}!")
        XCTAssertEqual(logs.lines, [])
    }

    func testAnUnknownKeyIsShownAsItselfAndLoggedOnce() {
        let unknown = text("sidebar.no_such_key", arg("text", "secret 4711"))
        let texts = russian()
        XCTAssertEqual(texts.resolve(unknown), "sidebar.no_such_key")
        XCTAssertEqual(texts.resolve(unknown), "sidebar.no_such_key")
        // Nested: the outer text still resolves.
        XCTAssertEqual(texts.resolve(text("preview.you", arg("text", unknown))), "Вы: sidebar.no_such_key")
        XCTAssertEqual(logs.lines, ["l10n: unknown key sidebar.no_such_key"])
    }

    func testAMissingArgumentIsEmptyAndLoggedOnceWithoutValues() {
        let texts = russian()
        let noAuthor = text("preview.author", arg("text", "secret 4711"), arg("extra", "x"))
        XCTAssertEqual(texts.resolve(noAuthor), "secret 4711 — пишет ")
        XCTAssertEqual(texts.resolve(noAuthor), "secret 4711 — пишет ")
        XCTAssertEqual(texts.resolve(text("typing.and_others", arg("first", "a"))), "a и ещё 0 участников")
        XCTAssertEqual(
            logs.lines,
            [
                "l10n: preview.author lacks the argument author", "l10n: typing.and_others lacks the argument count",
            ])
    }

    func testACountThatIsNoNumberShowsTheKey() {
        let texts = russian()
        let asText = text("typing.and_others", arg("first", "a"), arg("count", "4711"))
        XCTAssertEqual(texts.resolve(asText), "typing.and_others")
        XCTAssertEqual(texts.resolve(asText), "typing.and_others")
        XCTAssertEqual(logs.lines, ["l10n: typing.and_others: count is not a count"])
        // A count where text is expected prints as a number.
        XCTAssertEqual(texts.resolve(text("typing.typing_many", count(3, "names"))), "3 печатают…")
    }

    func testAMissingFormShowsTheKey() {
        let texts = russian()
        XCTAssertEqual(texts.resolve(text("halved", count(1))), "один")
        XCTAssertEqual(texts.resolve(text("halved", count(2))), "halved")
        XCTAssertEqual(logs.lines, ["l10n: halved lacks the form few"])
    }

    func testTheFirstOfTwoArgumentsWithOneNameCounts() {
        let twice = text("preview.you", arg("text", "first"), arg("text", "second"))
        XCTAssertEqual(russian().resolve(twice), "Вы: first")
        let counts = text("typing.and_others", arg("first", "a"), count(1), count(5))
        XCTAssertEqual(russian().resolve(counts), "a и ещё 1 участник")
    }

    func testNestingEnds() {
        var nested = text("preview.file")
        for _ in 0..<7 { nested = text("preview.you", arg("text", nested)) }
        let texts = russian()
        XCTAssertEqual(texts.resolve(nested), String(repeating: "Вы: ", count: 7) + "Файл")
        XCTAssertEqual(logs.lines, [])
        for _ in 0..<13 { nested = text("preview.you", arg("text", nested)) }
        XCTAssertEqual(texts.resolve(nested), String(repeating: "Вы: ", count: 8) + "preview.you")
        XCTAssertEqual(logs.lines, ["l10n: preview.you nested deeper than 8"])
    }

    func testAFileThatCannotBeReadGivesTheKeys() throws {
        let logs = logs!
        let missing = Texts(directory: directory, language: .th) { logs.write($0) }
        XCTAssertEqual(missing.resolve(text("preview.file")), "preview.file")
        try Data("{".utf8).write(to: directory.appendingPathComponent("es.json"))
        _ = Texts(directory: directory, language: .es) { logs.write($0) }
        XCTAssertEqual(
            logs.lines, ["l10n: cannot read th.json", "l10n: unknown key preview.file", "l10n: cannot read es.json"])
    }

    func testStringsAndTextsAreArguments() {
        XCTAssertEqual("a".textValue, .text(value: "a"))
        XCTAssertEqual(text("preview.file").textValue, .localized(value: text("preview.file")))
    }

    func testTheLanguage() {
        let system: [([String], TextLanguage)] = [
            ([], .en), (["fr-FR"], .en), (["ru-RU", "en"], .ru), (["uk-UA", "ru-RU"], .ru), (["ES_419"], .es),
            (["th"], .th), (["zh"], .zh), (["zh-CN"], .zh), (["zh-Hans-HK"], .zh), (["zh-Hans"], .zh),
            (["zh-Hant"], .en), (["zh-Hant-TW"], .en), (["zh-TW"], .en), (["zh-HK"], .en), (["zh-MO"], .en),
            (["zh-Hant", "es-MX"], .es), (["", "ru"], .ru),
        ]
        for (preferred, expected) in system {
            XCTAssertEqual(TextLanguage.choose(setting: .system, preferred: preferred), expected, "\(preferred)")
        }
        let set: [(AppLanguage, TextLanguage)] = [
            (.english, .en), (.russian, .ru), (.spanish, .es), (.thai, .th), (.chinese, .zh),
        ]
        for (setting, expected) in set {
            XCTAssertEqual(TextLanguage.choose(setting: setting, preferred: ["fr", "th"]), expected)
        }
    }
}
