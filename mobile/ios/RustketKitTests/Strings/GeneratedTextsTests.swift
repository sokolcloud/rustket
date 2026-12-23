import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// The files that crates/rustket-l10n writes, read by the resolver.
final class GeneratedTextsTests: XCTestCase {
    private struct Cases: Decodable {
        /// By language, then by the count as a string: the largest is no exact floating-point number.
        let cases: [String: [String: String]]
    }

    private static var generated: URL {
        let tests = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
        return KitFiles.folder("Generated", root: tests, bundleOf: GeneratedTextsTests.self)
    }

    private func file(_ language: TextLanguage) throws -> LanguageFile {
        let data = try Data(contentsOf: KitFiles.strings.appendingPathComponent("\(language.rawValue).json"))
        return try JSONDecoder().decode(LanguageFile.self, from: data)
    }

    func testThePluralRuleOfEveryLanguageIsTheDesktops() throws {
        let data = try Data(contentsOf: Self.generated.appendingPathComponent("plural-cases.json"))
        let cases = try JSONDecoder().decode(Cases.self, from: data).cases
        XCTAssertEqual(Set(cases.keys), Set(TextLanguage.allCases.map(\.rawValue)))
        for language in TextLanguage.allCases {
            let rule = try file(language).plural
            let expected = try XCTUnwrap(cases[language.rawValue])
            XCTAssertGreaterThan(expected.count, 130)
            XCTAssertNotNil(expected[String(Int64.max)])
            for (count, form) in expected {
                let number = try XCTUnwrap(Int64(count))
                XCTAssertEqual(rule.form(number).rawValue, form, "\(language.rawValue) \(count)")
            }
        }
    }

    func testEveryLanguageHasEveryKeyAndForm() throws {
        let english = try file(.en)
        XCTAssertFalse(english.texts.isEmpty)
        XCTAssertFalse(english.plurals.isEmpty)
        for language in TextLanguage.allCases {
            let own = try file(language)
            XCTAssertEqual(Set(own.texts.keys), Set(english.texts.keys), language.rawValue)
            XCTAssertEqual(Set(own.plurals.keys), Set(english.plurals.keys), language.rawValue)
            let forms = Set((Int64(0)...130).map { own.plural.form($0).rawValue })
            for (key, group) in own.plurals {
                XCTAssertTrue(forms.isSubset(of: group.keys), "\(language.rawValue) \(key)")
            }
        }
    }

    func testTheGeneratedFunctionsFillTheirTexts() {
        let expected: [(TextLanguage, others: String, one: String, two: String)] = [
            (.en, "alice and 2 others", "1 joined", "2 joined"),
            (.ru, "alice и ещё 2", "1 присоединился", "2 присоединились"),
        ]
        for (language, others, one, two) in expected {
            let texts = Texts(directory: KitFiles.strings, language: language) { XCTFail($0) }
            XCTAssertEqual(texts.resolve(L10n.typing_and_others(count: 2, first: "alice")), others)
            XCTAssertEqual(texts.resolve(L10n.videoconf_joined(count: 1)), one)
            XCTAssertEqual(texts.resolve(L10n.videoconf_joined(count: 2)), two)
            XCTAssertNotEqual(texts.resolve(L10n.account_avatar), L10n.account_avatar.key)
        }
    }
}
