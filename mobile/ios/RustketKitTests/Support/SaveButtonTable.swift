import Foundation

@testable import RustketKit

/// `mobile/rules/save-button.json`, read as strictly as the room list's.
struct SaveButtonTable: Decodable {
    let taps: [TapCase]
    let bases: [BaseCase]

    static func read() throws -> SaveButtonTable {
        // <repo>/mobile/ios/RustketKitTests/Support/SaveButtonTable.swift
        var mobile = URL(fileURLWithPath: #filePath)
        for _ in 0..<4 { mobile.deleteLastPathComponent() }
        let folder = KitFiles.folder("rules", root: mobile, bundleOf: SaveButtonTableTests.self)
        let data = try Data(contentsOf: folder.appendingPathComponent("save-button.json"))
        return try JSONDecoder().decode(SaveButtonTable.self, from: data)
    }

    private enum Member: String, CodingKey, CaseIterable { case taps, bases }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        taps = try members.decode([TapCase].self, forKey: .taps)
        bases = try members.decode([BaseCase].self, forKey: .bases)
    }

    struct TapCase: Decodable {
        let name: String
        let now: Button
        let drawn: Button
        let ms: Int?
        let counts: Bool

        private enum Member: String, CodingKey, CaseIterable { case name, now, drawn, ms, counts }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            name = try members.decode(String.self, forKey: .name)
            now = try members.decode(Button.self, forKey: .now)
            drawn = try members.decode(Button.self, forKey: .drawn)
            ms = try members.decode(Int?.self, forKey: .ms)
            counts = try members.decode(Bool.self, forKey: .counts)
        }
    }

    struct Button: Decodable {
        let editing: String?
        let failures: Int

        private enum Member: String, CodingKey, CaseIterable { case editing, failures }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            editing = try members.decode(String?.self, forKey: .editing)
            failures = try members.decode(Int.self, forKey: .failures)
        }
    }

    struct BaseCase: Decodable {
        let name: String
        let base: String?
        let text: String
        let outcome: Outcome
        let typedOn: Bool
        let open: Bool
        let after: String?
        let says: Bool

        enum Outcome: String, Decodable, CaseIterable {
            case saved, changedMeanwhile, refused, notConnected, lost, restored
        }

        private enum Member: String, CodingKey, CaseIterable {
            case name, base, text, outcome, typedOn, open, after, says
        }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            name = try members.decode(String.self, forKey: .name)
            base = try members.decode(String?.self, forKey: .base)
            text = try members.decode(String.self, forKey: .text)
            outcome = try members.decode(Outcome.self, forKey: .outcome)
            typedOn = try members.decode(Bool.self, forKey: .typedOn)
            open = try members.decode(Bool.self, forKey: .open)
            after = try members.decode(String?.self, forKey: .after)
            says = try members.decode(Bool.self, forKey: .says)
        }
    }
}
