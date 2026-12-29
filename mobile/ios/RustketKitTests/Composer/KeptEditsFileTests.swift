import RustketCore
import XCTest

@testable import RustketKit

/// The edits in the file of the texts, which an app of before reads too. No failure prints a text.
final class KeptEditsFileTests: XCTestCase {
    /// As the app before this one reads its file.
    private struct Before: Decodable {
        struct Draft: Decodable {
            let text: String
            let at: Int64
        }
        struct Message: Decodable {
            let rid: String
            let id: String?
            let text: String
            let at: Int64
        }
        let v: Int
        let user: String
        let drafts: [String: Draft]
        let unsent: [Message]
    }

    private func kept(_ message: String, _ base: String?, _ text: String) -> KeptTexts.Edit {
        KeptTexts.Edit(message: message, base: base, text: text, at: 5)
    }

    func testTheAppBeforeReadsTheRestOfTheFile() throws {
        let texts = KeptTexts(
            user: "alice", drafts: [Chat(rid: "r1"): .init(text: "Walnuts", at: 5)],
            messages: [.init(chat: Chat(rid: "r1"), id: "m1", text: "Pecans", at: 6)],
            edits: [
                Chat(rid: "r1"): [kept("m", "Almonds", "Hazelnuts"), kept("n", nil, "")],
                Chat(rid: "r2"): [kept("o", "", "x")],
            ])
        let bytes = try XCTUnwrap(try texts.encoded())
        let before = try JSONDecoder().decode(Before.self, from: bytes)
        XCTAssertEqual(before.v, 1)
        XCTAssertEqual(before.user, "alice")
        XCTAssertTrue(before.drafts["r1"]?.text == "Walnuts")
        XCTAssertTrue(before.unsent.map(\.text) == ["Pecans"])
        XCTAssertTrue(try KeptTexts(decoding: bytes) == texts)
    }

    /// The file of today, letter for letter.
    func testAFileWithoutEditsIsReadAndLooksAsItAlwaysDid() throws {
        let file = """
            {"v":1,"user":"alice","drafts":{"r1":{"text":"Walnuts","at":5,"quotes":[{"id":"a","at":7}]}},
            "unsent":[{"rid":"r1","id":"m1","text":"Pecans","at":6}]}
            """
        let texts = try KeptTexts(decoding: Data(file.utf8))
        XCTAssertTrue(texts.drafts[Chat(rid: "r1")]?.text == "Walnuts" && texts.messages.first?.text == "Pecans")
        XCTAssertTrue(texts.edits.isEmpty)
        let bytes = try XCTUnwrap(try texts.encoded())
        XCTAssertFalse(String(decoding: bytes, as: UTF8.self).contains("edits"))
        // The app before this one needs `drafts` and `unsent` also when there is nothing but an edit.
        let alone = try XCTUnwrap(
            try KeptTexts(user: "alice", edits: [Chat(rid: "r1"): [kept("m", nil, "x")]]).encoded())
        XCTAssertTrue(try JSONDecoder().decode(Before.self, from: alone).drafts.isEmpty)
    }

    /// The texts stay, whatever has become of an edit.
    func testADamagedEditIsLeftOut() throws {
        let long = String(repeating: "x", count: 256)
        let good = #"{"rid":"r1","id":"m","base":"a","text":"b","at":5}"#
        let table: [(String, [KeptTexts.Edit])] = [
            (#"[\#(good),{"rid":"r1","text":"b","at":5},5,null,{"rid":"r1","id":"n","at":5}]"#, [kept("m", "a", "b")]),
            (#"[{"rid":"r1","id":"","text":"b","at":5},{"rid":"r1","id":"\#(long)","text":"b","at":5}]"#, []),
            (#"[{"rid":"r1","id":"m","text":"b","at":5}]"#, [kept("m", nil, "b")]),
            ("5", []), (good, []), ("null", []), ("[]", []),
        ]
        for (number, (edits, read)) in table.enumerated() {
            let file = """
                {"v":1,"user":"alice","drafts":{"r1":{"text":"Walnuts","at":5}},"unsent":[],"edits":\(edits)}
                """
            let texts = try KeptTexts(decoding: Data(file.utf8))
            XCTAssertTrue(texts.drafts[Chat(rid: "r1")]?.text == "Walnuts", "number \(number)")
            XCTAssertTrue(texts.edits[Chat(rid: "r1")] ?? [] == read, "number \(number)")
        }
    }

    /// Of a message whose time nobody knew, as in a file of before, there is none.
    func testTheTimeOfTheMessageIsKept() throws {
        var edit = kept("m", "a", "b")
        edit.atMs = 77
        let bytes = try XCTUnwrap(try KeptTexts(user: "alice", edits: [Chat(rid: "r1"): [edit]]).encoded())
        XCTAssertEqual(try KeptTexts(decoding: bytes).edits[Chat(rid: "r1")]?.first?.atMs, 77)
        XCTAssertEqual(edit.back(kept("m", "a", "c")).atMs, 77)
        XCTAssertEqual(kept("m", "a", "c").back(edit).atMs, 77)
    }

    func testOfARoomThatIsEncryptedNoEditIsHeld() {
        var written = WrittenTexts()
        written.hold(
            KeptTexts(
                user: "alice", edits: [Chat(rid: "r1"): [kept("m", "a", "b")], Chat(rid: "r2"): [kept("m", "a", "b")]]))
        written.move(.banned(rid: "r1", numbers: []), after: 0)
        XCTAssertEqual(written.edits.keys.map(\.rid), ["r2"])
    }
}
