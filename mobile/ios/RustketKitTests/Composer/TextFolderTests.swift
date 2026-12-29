import RustketCore
import XCTest

@testable import RustketKit

final class TextFolderTests: XCTestCase {
    private var dirs: TempDirs!
    private var disk: HeldFiles!

    override func setUpWithError() throws {
        dirs = try TempDirs()
        disk = HeldFiles(dirs.texts)
    }

    override func tearDown() { dirs.remove() }

    private func texts(_ words: String = "Walnuts", user: String = "u1") -> KeptTexts {
        KeptTexts(
            user: user, drafts: [Chat(rid: "r1"): KeptTexts.Draft(text: words, at: 5)],
            messages: [
                KeptTexts.Message(chat: Chat(rid: "r1"), id: nil, text: "first \(words)", at: 6),
                KeptTexts.Message(chat: Chat(rid: "r2"), id: "m1", text: "second \(words)", at: 7),
            ])
    }

    private func latest(_ texts: KeptTexts?) -> LatestTexts {
        let latest = LatestTexts()
        latest.set(texts, revision: 1, isBan: false)
        return latest
    }

    func testWhatIsWrittenIsRead() async throws {
        let none = try await disk.read("a")
        XCTAssertNil(none)
        let texts = texts("Žluťoučký 🐴\n\"kůň\"")
        let value = try await disk.write("a", latest(texts))
        XCTAssertEqual(value?.revision, 1)
        XCTAssertEqual(disk.names, ["a.json"])
        let read = try await disk.read("a")
        XCTAssertTrue(read == texts)
        // Nothing to keep: no file.
        _ = try await disk.write("a", latest(KeptTexts(user: "u1")))
        XCTAssertEqual(disk.names, [])
        let banned = try await disk.write("a", latest(nil))
        XCTAssertNil(banned)
        XCTAssertEqual(disk.names, [])
    }

    func testATextOfAMebibyteIsKeptAndNoneThatIsLonger() async throws {
        let most = String(repeating: "x", count: KeptTexts.longest)
        var texts = KeptTexts(
            user: "u1",
            drafts: [Chat(rid: "r1"): .init(text: most, at: 1), Chat(rid: "r2"): .init(text: most + "y", at: 1)])
        texts.messages = [
            .init(chat: Chat(rid: "r1"), text: most + "y", at: 1), .init(chat: Chat(rid: "r2"), text: "z", at: 1),
        ]
        _ = try await disk.write("a", latest(texts))
        let read = try await disk.read("a")
        XCTAssertTrue(read?.drafts.keys.map(\.rid).sorted() == ["r1"])
        XCTAssertTrue(read?.drafts[Chat(rid: "r1")]?.text == most)
        XCTAssertEqual(read?.messages.count, 1)
    }

    func testAFileThatIsNotUnderstoodIsDeleted() async throws {
        for (number, words) in ["{\"v\":1,\"us", "{\"v\":2,\"user\":\"u1\",\"drafts\":{},\"unsent\":[]}", ""]
            .enumerated()
        {
            try Data(words.utf8).write(to: disk.file("a.json"))
            do {
                _ = try await disk.read("a")
                XCTFail("understood")
            } catch let broken as BrokenTexts {
                XCTAssertEqual(broken.why, number == 1 ? "OtherVersion" : "DecodingError")
            }
            XCTAssertEqual(disk.names, [])
        }
    }

    func testAFileThatCannotBeReadStays() async throws {
        _ = try await disk.write("a", latest(texts()))
        let path = disk.file("a.json").path
        try FileManager.default.setAttributes([.posixPermissions: 0], ofItemAtPath: path)
        do {
            _ = try await disk.read("a")
            XCTFail("read")
        } catch {
            XCTAssertFalse(error is BrokenTexts)
        }
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: path)
        let read = try await disk.read("a")
        XCTAssertTrue(read == texts())
    }

    /// The text that was the newest when the write began may not be written any more when its bytes are there.
    func testAWriteTakesWhatMayBeWrittenAtItsLastMoment() async throws {
        let latest = latest(texts("Walnuts"))
        let gate = disk.hold(.write)
        let disk = disk!
        let write = Task { try await disk.write("a", latest) }
        latest.set(texts("Pecans"), revision: 2, isBan: true)
        gate.open()
        let value = try await write.value
        XCTAssertEqual(value?.revision, 2)
        XCTAssertTrue(disk.holds("Pecans"))
        XCTAssertFalse(disk.holds("Walnuts"))
        let value2 = try XCTUnwrap(latest.value)
        latest.set(texts("Pecans too"), revision: 3, isBan: false)
        XCTAssertTrue(latest.allows(value2), "a newer text alone holds up nothing")
        latest.set(nil, revision: 4, isBan: false)
        XCTAssertFalse(latest.allows(value2))
    }

    func testTheSweep() async throws {
        for name in ["a.json", "a.new", "b.json", "d.json", "other.txt"] {
            try Data("x".utf8).write(to: disk.file(name))
        }
        // A core that knows none may have lost its configuration.
        try await disk.sweep(known: [])
        XCTAssertEqual(disk.names, ["a.json", "b.json", "d.json", "other.txt"])
        try await disk.sweep(known: ["a", "c", "d"])
        XCTAssertEqual(disk.names, ["a.json", "d.json", "other.txt"])
    }

    func testWhetherThereIsAFile() async throws {
        func there(_ server: String) async throws -> Bool { try await disk.exists(server) }
        var isThere = try await there("a")
        XCTAssertFalse(isThere)
        // Also one that nobody can read or understand.
        try Data("x".utf8).write(to: disk.file("a.json"))
        try FileManager.default.setAttributes([.posixPermissions: 0], ofItemAtPath: disk.file("a.json").path)
        isThere = try await there("a")
        XCTAssertTrue(isThere)
        isThere = try await there("b")
        XCTAssertFalse(isThere)
        XCTAssertEqual(disk.names, ["a.json"], "it is left as it is")
    }

    func testAnIdNamesNoOtherFolder() async throws {
        _ = try await disk.write("../a/b", latest(texts()))
        XCTAssertEqual(disk.names.count, 1)
        try await disk.sweep(known: ["../a/b"])
        XCTAssertEqual(disk.names.count, 1)
        try await disk.delete("../a/b")
        XCTAssertEqual(disk.names, [])
    }

    func testNothingOfItIsPrinted() {
        let texts = texts("Walnuts")
        let latest = latest(texts)
        var printed = ""
        for value in [texts, texts.drafts[Chat(rid: "r1")]!, texts.messages[0], latest, latest.value!] as [Any] {
            printed += "\(value)" + String(reflecting: value)
            dump(value, to: &printed)
        }
        XCTAssertFalse(printed.contains("Walnuts"))
        XCTAssertFalse(printed.contains("u1"))
    }
}
