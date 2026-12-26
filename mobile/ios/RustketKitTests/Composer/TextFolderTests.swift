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
            user: user, drafts: ["r1": KeptTexts.Draft(text: words, at: 5)],
            messages: [
                KeptTexts.Message(rid: "r1", id: nil, text: "first \(words)", at: 6),
                KeptTexts.Message(rid: "r2", id: "m1", text: "second \(words)", at: 7),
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
            user: "u1", drafts: ["r1": .init(text: most, at: 1), "r2": .init(text: most + "y", at: 1)])
        texts.messages = [.init(rid: "r1", text: most + "y", at: 1), .init(rid: "r2", text: "z", at: 1)]
        _ = try await disk.write("a", latest(texts))
        let read = try await disk.read("a")
        XCTAssertTrue(read?.drafts.keys.sorted() == ["r1"])
        XCTAssertTrue(read?.drafts["r1"]?.text == most)
        XCTAssertEqual(read?.messages.count, 1)
    }

    func testAFileThatIsNotUnderstoodIsPutAside() async throws {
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
            XCTAssertEqual(disk.names, ["a.broken"])
            XCTAssertEqual(try Data(contentsOf: disk.file("a.broken")), Data(words.utf8))
        }
        try await disk.delete("a")
        XCTAssertEqual(disk.names, [])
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
        let now = Date()
        func lay(_ name: String, days: Double = 0) throws {
            try Data("x".utf8).write(to: disk.file(name))
            try FileManager.default.setAttributes(
                [.modificationDate: now.addingTimeInterval(-days * 24 * 3600)], ofItemAtPath: disk.file(name).path)
        }
        let all = ["a.json", "a.broken", "a.new", "b.json", "b.broken", "c.broken", "d.json", "other.txt"]
        for name in all { try lay(name, days: name == "c.broken" ? 31 : 29) }
        // A core that knows none may have lost its configuration.
        try await disk.sweep(known: [], now: now)
        XCTAssertEqual(disk.names, ["a.broken", "a.json", "b.broken", "b.json", "d.json", "other.txt"])
        try lay("c.broken", days: 31)
        try await disk.sweep(known: ["a", "c", "d"], now: now)
        XCTAssertEqual(disk.names, ["a.broken", "a.json", "d.json", "other.txt"])
    }

    func testAnIdNamesNoOtherFolder() async throws {
        _ = try await disk.write("../a/b", latest(texts()))
        XCTAssertEqual(disk.names.count, 1)
        try await disk.sweep(known: ["../a/b"], now: Date())
        XCTAssertEqual(disk.names.count, 1)
        try await disk.delete("../a/b")
        XCTAssertEqual(disk.names, [])
    }

    func testNothingOfItIsPrinted() {
        let texts = texts("Walnuts")
        let latest = latest(texts)
        var printed = ""
        for value in [texts, texts.drafts["r1"]!, texts.messages[0], latest, latest.value!] as [Any] {
            printed += "\(value)" + String(reflecting: value)
            dump(value, to: &printed)
        }
        XCTAssertFalse(printed.contains("Walnuts"))
        XCTAssertFalse(printed.contains("u1"))
    }
}
