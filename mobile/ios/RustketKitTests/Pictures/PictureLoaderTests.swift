import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// The avatars: when one is fetched, kept, shown and forgotten. A picture here is the text of its bytes.
@MainActor
final class PictureLoaderTests: XCTestCase {
    private let clock = ManualClock()
    private let server = FakePictures()
    private let decoder = FakeDecoder()
    private var loader: PictureLoader<String>!
    private let viewer = UUID()

    override func setUp() async throws {
        make()
    }

    override func tearDown() async throws {
        server.openAll()
        loader.close()
        loader = nil
    }

    private func make(limit: Int = 32 << 20) {
        loader?.close()
        let decoder = decoder
        loader = PictureLoader(clock: clock.model, limit: limit) { await decoder.decode($0, $1) }
        loader.connect { [server] in try await server.fetch($0, $1) }
    }

    private enum Seen: Equatable {
        case nothing
        case letter(String)
        case picture(String)
    }

    private func ask(_ address: String, of id: String = "s1", pixels: Int = 10, for viewer: UUID? = nil) -> Seen {
        switch loader.ask(server: id, address: address, pixels: pixels, for: viewer ?? self.viewer) {
        case nil: return .nothing
        case .picture(let text)?: return .picture(text)
        case .letter(let letter)?: return .letter(letter.text)
        }
    }

    private func shows(_ address: String, of id: String = "s1", for viewer: UUID? = nil) async throws {
        try await waitUntil("the picture") { ask(address, of: id, for: viewer) == .picture("\(id) \(address)") }
    }

    /// Every download has returned and what it brought was taken.
    private func settled(_ count: Int) async throws {
        try await waitUntil("\(count) downloads, there are \(server.asked.count)") {
            server.asked.count == count && server.inside == 0
        }
        try await quietWindow(0.05)
        XCTAssertEqual(server.asked.count, count)
    }

    // One download

    func testManyViewersShareOneDownload() async throws {
        server.hold("/avatar/room/r1")
        let viewers = (0..<20).map { _ in UUID() }
        for viewer in viewers { XCTAssertEqual(ask("/avatar/room/r1", for: viewer), .nothing) }
        try await waitUntil("asked") { server.asked.count == 1 }
        let before = loader.changes
        server.open("/avatar/room/r1")
        try await waitUntil("told") { loader.changes > before }
        for viewer in viewers { XCTAssertEqual(ask("/avatar/room/r1", for: viewer), .picture("s1 /avatar/room/r1")) }
        XCTAssertEqual(ask("/avatar/room/r1", for: UUID()), .picture("s1 /avatar/room/r1"))
        try await settled(1)
    }

    func testThePictureIsDecodedAtTheSizeAskedAndOffTheMainThread() async throws {
        _ = ask("/avatar/bob", pixels: 96)
        try await waitUntil("decoded") { decoder.sizes == [96] }
        try await waitUntil("shown") { ask("/avatar/bob", pixels: 96) != .nothing }
        XCTAssertFalse(decoder.wasOnMain)
        // Another size is another picture.
        XCTAssertEqual(ask("/avatar/bob", pixels: 48), .nothing)
        try await settled(2)
        XCTAssertEqual(decoder.sizes, [96, 48])
    }

    func testAnEmptyAddressIsNeverAskedFor() async throws {
        try await shows("/avatar/a")
        XCTAssertEqual(ask(""), .nothing)
        try await settled(1)
    }

    func testAccountsNeverShareAPicture() async throws {
        let other = UUID()
        try await shows("/avatar/room/r1", of: "s1")
        try await shows("/avatar/room/r1", of: "s2", for: other)
        XCTAssertEqual(server.asked, ["s1 /avatar/room/r1", "s2 /avatar/room/r1"])
    }

    // The queue

    func testAtMostFourAtOnceAndTheOldestWishFirst() async throws {
        let names = (0..<300).map { "/avatar/room/r\($0)" }
        for name in names { server.hold(name) }
        let viewers = names.map { name -> UUID in
            let viewer = UUID()
            _ = ask(name, for: viewer)
            return viewer
        }
        try await waitUntil("four") { server.inside == 4 }
        try await quietWindow(0.05)
        XCTAssertEqual(Set(server.asked), Set(names[0..<4].map { "s1 \($0)" }))
        // Three go before their turn has come, one while it is under way.
        for number in [0, 4, 5, 6] { loader.leave(viewers[number]) }
        server.open(names[1])
        try await waitUntil("the next") { server.asked.count == 5 }
        XCTAssertEqual(server.asked.last, "s1 \(names[7])")
        server.openAll()
        try await settled(297)
        XCTAssertEqual(server.most, 4)
        XCTAssertFalse(server.asked.contains { ["s1 \(names[4])", "s1 \(names[5])", "s1 \(names[6])"].contains($0) })
        // The one that was under way is kept all the same.
        XCTAssertEqual(ask(names[0], for: UUID()), .picture("s1 \(names[0])"))
    }

    func testAServerThatHangsDoesNotHoldUpAnother() async throws {
        for number in 0..<5 {
            server.hold("/avatar/\(number)")
            _ = ask("/avatar/\(number)", for: UUID())
        }
        try await waitUntil("four") { server.inside == 4 }
        try await shows("/avatar/other", of: "s2")
        XCTAssertEqual(server.asked.count, 5)
    }

    func testAskingAgainKeepsThePlaceInTheQueue() async throws {
        for number in 0..<4 {
            server.hold("/avatar/\(number)")
            _ = ask("/avatar/\(number)", for: UUID())
        }
        let (first, second) = (UUID(), UUID())
        _ = ask("/avatar/first", for: first)
        _ = ask("/avatar/second", for: second)
        _ = ask("/avatar/first", for: first)
        server.open("/avatar/0")
        try await waitUntil("the next") { server.asked.count >= 5 }
        XCTAssertEqual(server.asked[4], "s1 /avatar/first")
    }

    func testAViewerHasOneWish() async throws {
        for number in 0..<4 {
            server.hold("/avatar/\(number)")
            _ = ask("/avatar/\(number)", for: UUID())
        }
        _ = ask("/avatar/old")
        _ = ask("/avatar/new")
        server.openAll()
        try await settled(5)
        XCTAssertEqual(server.asked.last, "s1 /avatar/new")
    }

    /// One of two that wait for the same picture leaves.
    func testAPictureIsFetchedAsLongAsSomebodyWaits() async throws {
        for number in 0..<4 {
            server.hold("/avatar/\(number)")
            _ = ask("/avatar/\(number)", for: UUID())
        }
        let other = UUID()
        _ = ask("/avatar/both")
        _ = ask("/avatar/both", for: other)
        loader.leave(viewer)
        server.openAll()
        try await shows("/avatar/both", for: other)
    }

    // The cache

    func testTheCacheIsBoundedAndForgetsTheLeastRecentlyUsed() async throws {
        // Three pictures of 10 × 10.
        make(limit: 1200)
        for name in ["1", "2", "3"] { try await shows("/avatar/\(name)") }
        try await shows("/avatar/1")
        try await shows("/avatar/4")
        XCTAssertEqual(loader.bytes, 1200)
        try await settled(4)
        for name in ["1", "3", "4"] { XCTAssertNotEqual(ask("/avatar/\(name)", for: UUID()), .nothing, name) }
        XCTAssertEqual(ask("/avatar/2", for: UUID()), .nothing)
    }

    func testAnEmptiedCacheLeavesWhatIsOnScreen() async throws {
        try await shows("/avatar/a")
        loader.emptyCache()
        XCTAssertEqual(loader.bytes, 0)
        XCTAssertEqual(ask("/avatar/a"), .picture("s1 /avatar/a"))
        try await settled(1)
        // Whoever comes later fetches it again.
        XCTAssertEqual(ask("/avatar/a", for: UUID()), .nothing)
        try await settled(2)
    }

    func testTheBackgroundEmptiesTheCacheAndFetchesNothing() async throws {
        try await shows("/avatar/a")
        loader.scene(inFront: false)
        XCTAssertEqual(loader.bytes, 0)
        let other = UUID()
        XCTAssertEqual(ask("/avatar/b", for: other), .nothing)
        try await settled(1)
        loader.scene(inFront: true)
        try await shows("/avatar/b", for: other)
        XCTAssertEqual(ask("/avatar/a"), .picture("s1 /avatar/a"))
        try await settled(2)
    }

    // Failures

    private func pause(_ duration: Duration) async throws {
        try await waitUntil("a pause of \(duration), there are \(clock.waits)") { clock.waits == [duration] }
    }

    func testAFailureIsNotTriedAgainBeforeItsPause() async throws {
        server.fail("/avatar/x", FfiError.Network(reason: "down"))
        XCTAssertEqual(ask("/avatar/x"), .nothing)
        try await pause(.seconds(15))
        for _ in 0..<50 { XCTAssertEqual(ask("/avatar/x"), .nothing) }
        clock.advance(by: .milliseconds(14_999))
        XCTAssertEqual(ask("/avatar/x", for: UUID()), .nothing)
        try await settled(1)
        server.fail("/avatar/x", nil)
        // By itself, without another question.
        let before = loader.changes
        clock.advance(by: .milliseconds(1))
        try await waitUntil("told") { loader.changes > before }
        try await shows("/avatar/x")
        try await settled(2)
        XCTAssertEqual(clock.waits, [])
    }

    /// The pause has ended and its task has not run yet when another viewer leaves.
    func testAViewerThatLeavesDoesNotLoseTheTryThatIsDue() async throws {
        let other = UUID()
        try await shows("/avatar/y", for: other)
        server.fail("/avatar/x", FfiError.Timeout)
        _ = ask("/avatar/x")
        try await pause(.seconds(15))
        server.fail("/avatar/x", nil)
        clock.advance(by: .seconds(15))
        loader.leave(other)
        try await settled(3)
        XCTAssertNotEqual(ask("/avatar/x"), .nothing)
    }

    func testNoPauseRunsInTheBackground() async throws {
        server.fail("/avatar/x", FfiError.Timeout)
        _ = ask("/avatar/x")
        try await pause(.seconds(15))
        loader.scene(inFront: false)
        try await waitUntil("stopped") { clock.waits.isEmpty }
        clock.advance(by: .seconds(20))
        server.fail("/avatar/x", nil)
        loader.scene(inFront: true)
        try await shows("/avatar/x")
        try await settled(2)
    }

    func testThePauseGrows() async throws {
        server.fail("/avatar/x", FfiError.Timeout)
        _ = ask("/avatar/x")
        for (number, seconds) in [15, 30, 60, 120, 240, 480, 600, 600].enumerated() {
            try await pause(.seconds(seconds))
            XCTAssertEqual(server.asked.count, number + 1)
            clock.advance(by: .seconds(seconds))
        }
        // Once it came the count starts anew.
        try await pause(.seconds(600))
        server.fail("/avatar/x", nil)
        clock.advance(by: .seconds(600))
        try await shows("/avatar/x")
        server.fail("/avatar/x", FfiError.Timeout)
        loader.changed(ChangedAvatar(username: "x", userId: nil, rooms: []), of: "s1")
        try await pause(.seconds(15))
    }

    func testWhatCannotBeShownWaitsAnHour() async throws {
        server.fail("/avatar/big", FfiError.Unsupported(reason: "too large"))
        _ = ask("/avatar/big")
        try await pause(.seconds(3600))
        loader.leave(viewer)
        XCTAssertEqual(clock.waits, [])
        // One that the app cannot decode.
        decoder.refuse("s1 /avatar/odd")
        _ = ask("/avatar/odd")
        try await pause(.seconds(3600))
        XCTAssertEqual(decoder.sizes.count, 1)
    }

    func testAnAccountThatMayNotAskIsNeverAskedAgainByItself() async throws {
        let errors: [FfiError] = [.NotSignedIn, .AccountStopped, .CleartextNotAllowed(reason: "x")]
        for (number, error) in errors.enumerated() {
            server.fail("/avatar/\(number)", error)
            _ = ask("/avatar/\(number)", for: UUID())
        }
        try await settled(3)
        XCTAssertEqual(clock.waits, [])
        clock.advance(by: .seconds(1_000_000))
        for number in 0..<3 { XCTAssertEqual(ask("/avatar/\(number)", for: UUID()), .nothing) }
        try await settled(3)
    }

    func testTheErrorsDecideThePause() async {
        let network = FfiError.Network(reason: "x")
        // The last two may be the login page of a hotel's network.
        for error in [
            network, .Timeout, .Server(reason: "x"), .NotConnected, .Certificate(host: nil), .Tls(reason: "x"),
        ] {
            XCTAssertEqual(PictureRules.failure(error), .passing)
        }
        for error in [FfiError.NotSignedIn, .AccountStopped, .CleartextNotAllowed(reason: "x")] {
            XCTAssertEqual(PictureRules.failure(error), .final)
        }
        for error in [FfiError.InvalidArgument(reason: "x"), .Unsupported(reason: "x"), .Internal(reason: "x")] {
            XCTAssertEqual(PictureRules.failure(error), .lasting)
        }
        XCTAssertEqual(PictureRules.failure(NoFfiError()), .lasting)
    }

    func testARetryForgetsWhatMayHavePassedButNotWhatCannotBeShown() async throws {
        server.fail("/avatar/net", FfiError.Network(reason: "down"))
        server.fail("/avatar/out", FfiError.NotSignedIn)
        server.fail("/avatar/odd", FfiError.Unsupported(reason: "x"))
        let viewers = (0..<4).map { _ in UUID() }
        _ = ask("/avatar/net", for: viewers[0])
        _ = ask("/avatar/out", for: viewers[1])
        _ = ask("/avatar/odd", for: viewers[2])
        _ = ask("/avatar/net", of: "s2", for: viewers[3])
        try await settled(4)
        for name in ["net", "out", "odd"] { server.fail("/avatar/\(name)", nil) }
        // Signed in again, or back online: at once, for those who still wait.
        loader.retry("s1")
        try await settled(6)
        XCTAssertEqual(ask("/avatar/net", for: viewers[0]), .picture("s1 /avatar/net"))
        XCTAssertEqual(ask("/avatar/out", for: viewers[1]), .picture("s1 /avatar/out"))
        XCTAssertEqual(ask("/avatar/odd", for: viewers[2]), .nothing)
        XCTAssertEqual(ask("/avatar/net", of: "s2", for: viewers[3]), .nothing)
        try await settled(6)
    }

    // The server's letters, and SVG

    func testTheServersLettersNeedNoDecoder() async throws {
        let letter = LetterAvatar(background: 0xFF10_529E, foreground: 0xFFFF_FFFF, text: "M")
        server.answer("/avatar/maya", Records.asset("<svg/>", type: "image/svg+xml", letter: letter))
        _ = ask("/avatar/maya")
        try await waitUntil("the letter") { ask("/avatar/maya") == .letter("M") }
        XCTAssertEqual(decoder.sizes, [])
    }

    func testNoDecoderSeesAnSvgOrWhatIsNoImage() async throws {
        let answers = [
            Records.asset("<svg/>", type: "image/svg+xml"), Records.asset("PNG", type: "image/svg+xml"),
            Records.asset("<html/>", type: "text/html"), Records.asset("PDF", type: "application/pdf"),
            // Under a false name, or none.
            Records.asset("<svg/>"), Records.asset("\u{FEFF} \r\n\t<?xml?><svg/>", type: nil),
        ]
        for (number, answer) in answers.enumerated() {
            server.answer("/avatar/\(number)", answer)
            _ = ask("/avatar/\(number)", for: UUID())
        }
        try await settled(answers.count)
        XCTAssertEqual(decoder.sizes, [])
        XCTAssertEqual(clock.waits, [.seconds(3600)])
        for number in answers.indices { XCTAssertEqual(ask("/avatar/\(number)", for: UUID()), .nothing) }
        // One without a type may be a picture.
        server.answer("/avatar/plain", Records.asset("plain", type: nil))
        _ = ask("/avatar/plain")
        try await waitUntil("the picture") { ask("/avatar/plain") == .picture("plain") }
        XCTAssertTrue(PictureRules.mayDecode(Records.asset("")))
    }

    /// A decoder would unpack or read them, whatever type they come with.
    func testNoDecoderSeesAnSvgInOtherBytes() async throws {
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"/>"
        let little = try XCTUnwrap(svg.data(using: .utf16LittleEndian))
        let big = try XCTUnwrap(svg.data(using: .utf16BigEndian))
        for bytes in [Data([0x1F, 0x8B, 0x08, 0]), Data([0xFF, 0xFE]) + little, Data([0xFE, 0xFF]) + big] {
            for type in ["image/png", nil] {
                XCTAssertFalse(PictureRules.mayDecode(Asset(bytes: bytes, contentType: type, letter: nil)))
            }
        }
        // A JPEG begins with one of these bytes too.
        XCTAssertTrue(
            PictureRules.mayDecode(Asset(bytes: Data([0xFF, 0xD8, 0xFF, 0xE0]), contentType: nil, letter: nil)))
    }

    // Late answers

    func testASignOutForgetsTheAccountsPicturesAndLateAnswers() async throws {
        let (late, other) = (UUID(), UUID())
        try await shows("/avatar/a")
        try await shows("/avatar/a", of: "s2", for: other)
        server.hold("/avatar/late")
        _ = ask("/avatar/late", for: late)
        try await waitUntil("under way") { server.inside == 1 }
        // What is asked for from now on is refused.
        server.fail("/avatar/a", FfiError.NotSignedIn)
        server.fail("/avatar/late", FfiError.NotSignedIn)
        let before = loader.changes
        loader.drop("s1")
        XCTAssertGreaterThan(loader.changes, before)
        XCTAssertEqual(ask("/avatar/a"), .nothing)
        XCTAssertEqual(ask("/avatar/a", of: "s2", for: other), .picture("s2 /avatar/a"))
        server.open("/avatar/late")
        try await settled(5)
        XCTAssertEqual(ask("/avatar/late", for: late), .nothing)
        XCTAssertEqual(ask("/avatar/late", for: UUID()), .nothing)
        XCTAssertEqual(loader.bytes, 400)
    }

    /// Another user asks for the same address while the answer for the last one is still under way.
    func testTheAnswerForTheLastUserIsNotTheNextOnes() async throws {
        server.hold("/avatar/a")
        _ = ask("/avatar/a")
        try await waitUntil("under way") { server.inside == 1 }
        let old = server.gate("/avatar/a")
        server.hold("/avatar/a")
        server.answer("/avatar/a", Records.asset("new"))
        loader.drop("s1")
        try await waitUntil("asked again") { server.asked.count == 2 }
        old?.open()
        try await waitUntil("the old one returned") { server.inside == 1 }
        try await quietWindow(0.05)
        XCTAssertEqual(ask("/avatar/a"), .nothing)
        XCTAssertEqual(loader.bytes, 0)
        server.open("/avatar/a")
        try await waitUntil("the new one") { ask("/avatar/a") == .picture("new") }
    }

    /// The old picture is being decoded when the notice comes.
    func testALateDecodeOfAChangedAvatarIsNotKept() async throws {
        let address = "https://chat.example.com/avatar/bob?size=128"
        let gate = Gate()
        decoder.hold(at: gate)
        _ = ask(address)
        try await waitUntil("decoding") { decoder.sizes.count == 1 }
        server.answer(address, Records.asset("new"))
        loader.changed(ChangedAvatar(username: "bob", userId: nil, rooms: []), of: "s1")
        gate.open()
        try await waitUntil("the new one") { ask(address) != .nothing }
        XCTAssertEqual(ask(address), .picture("new"))
        try await settled(2)
        XCTAssertEqual(ask(address, for: UUID()), .picture("new"))
    }

    /// A download that counts no more still takes a place of its server: Swift cannot stop it.
    func testDroppedDownloadsCountAmongTheFour() async throws {
        for number in 0..<4 {
            server.hold("/avatar/\(number)")
            _ = ask("/avatar/\(number)", for: UUID())
        }
        try await waitUntil("four") { server.inside == 4 }
        loader.drop("s1")
        _ = ask("/avatar/other")
        try await quietWindow(0.05)
        XCTAssertEqual(server.asked.count, 4)
        server.openAll()
        try await shows("/avatar/other")
        XCTAssertEqual(server.most, 4)
    }

    func testNothingIsKeptOrAskedAfterClose() async throws {
        server.hold("/avatar/a")
        _ = ask("/avatar/a")
        server.fail("/avatar/x", FfiError.Timeout)
        _ = ask("/avatar/x", for: UUID())
        try await waitUntil("a pause") { !clock.waits.isEmpty }
        loader.close()
        XCTAssertEqual(clock.waits, [])
        server.openAll()
        try await settled(2)
        XCTAssertEqual(ask("/avatar/a"), .nothing)
        loader.retry("s1")
        loader.scene(inFront: true)
        try await settled(2)
        XCTAssertEqual(loader.bytes, 0)
    }

    // Changed avatars

    func testAChangeForgetsThePicturesItNames() async throws {
        let addresses = [
            "https://chat.example.com/avatar/bob?size=128", "https://chat.example.com/avatar/uid/U1?size=128",
            "https://chat.example.com/avatar/room/R1?size=128&etag=x", "https://chat.example.com/avatar/room/D1",
            "https://chat.example.com/avatar/alice?size=128",
        ]
        let viewers = addresses.map { _ in UUID() }
        for (address, viewer) in zip(addresses, viewers) { try await shows(address, for: viewer) }
        let other = UUID()
        try await shows(addresses[0], of: "s2", for: other)
        for address in addresses { server.answer(address, Records.asset("new")) }
        // The room's discussion shows the room's picture.
        loader.changed(ChangedAvatar(username: "bob", userId: "U1", rooms: ["R1", "D1"]), of: "s1")
        for (address, viewer) in zip(addresses, viewers).dropLast() {
            XCTAssertEqual(ask(address, for: viewer), .nothing)
        }
        XCTAssertEqual(ask(addresses[4], for: viewers[4]), .picture("s1 \(addresses[4])"))
        XCTAssertEqual(ask(addresses[0], of: "s2", for: other), .picture("s2 \(addresses[0])"))
        try await settled(10)
        for (address, viewer) in zip(addresses, viewers).dropLast() {
            XCTAssertEqual(ask(address, for: viewer), .picture("new"))
        }
    }

    func testAddressesAreReadByTheirPath() async {
        func names(_ address: String, _ user: String? = nil, _ id: String? = nil, _ room: String? = nil) -> Bool {
            ChangedAvatar(username: user, userId: id, rooms: Set([room].compactMap { $0 })).has(address)
        }
        XCTAssertTrue(names("https://h/avatar/bob?size=128", "bob"))
        XCTAssertTrue(names("https://h/chat/avatar/j%C3%BCrgen?size=128", "jürgen"))
        XCTAssertTrue(names("https://h/avatar/uid/U1", nil, "U1"))
        XCTAssertTrue(names("https://h/avatar/room/R1?etag=a%20b", nil, nil, "R1"))
        // Names that are words of the path.
        XCTAssertTrue(names("https://h/avatar/avatar?size=128", "avatar"))
        XCTAssertTrue(names("https://h/avatar/room", "room"))
        // A room's id is no user name, nor the reverse.
        XCTAssertFalse(names("https://h/avatar/room/R1", "R1"))
        XCTAssertFalse(names("https://h/avatar/R1", nil, nil, "R1"))
        XCTAssertFalse(names("https://h/avatar/bobby", "bob"))
        XCTAssertFalse(names("https://h/file-upload/x/avatar.png", "avatar.png"))
        XCTAssertFalse(names("https://h/avatar/", "bob"))
        XCTAssertFalse(names("https://h/avatar/uid/U1"))
        XCTAssertFalse(names("", "bob"))
    }

    func testNothingOfAPictureIsPrinted() async throws {
        server.hold("/avatar/held-7Hq")
        _ = ask("/avatar/held-7Hq", of: "s-7Hq")
        let letter = LetterAvatar(background: 0, foreground: 0, text: "7Hq")
        let shown: [PictureLoader<String>.Shown] = [.picture("7Hq"), .letter(letter)]
        for value in [loader as Any, ChangedAvatar(username: "7Hq", userId: nil, rooms: ["7Hq"])] + shown {
            var text = "\(value)" + String(reflecting: value)
            dump(value, to: &text)
            XCTAssertFalse(text.contains("7Hq"), "\(type(of: value))")
        }
    }
}

/// Answers for the pictures' addresses, from any thread. Without an answer a picture is "<server> <address>".
final class FakePictures: @unchecked Sendable {
    private let lock = NSLock()
    private var questions: [String] = []
    private var running = 0
    private var greatest = 0
    private var gates: [String: Gate] = [:]
    private var errors: [String: any Error] = [:]
    private var answers: [String: Asset] = [:]

    var asked: [String] { lock.withLock { questions } }
    var inside: Int { lock.withLock { running } }
    var most: Int { lock.withLock { greatest } }

    func hold(_ address: String) { lock.withLock { gates[address] = Gate() } }

    func gate(_ address: String) -> Gate? { lock.withLock { gates[address] } }

    func open(_ address: String) { lock.withLock { gates.removeValue(forKey: address) }?.open() }

    func openAll() {
        let all = lock.withLock {
            defer { gates = [:] }
            return gates.values
        }
        for gate in all { gate.open() }
    }

    func fail(_ address: String, _ error: (any Error)?) { lock.withLock { errors[address] = error } }

    func answer(_ address: String, _ asset: Asset) { lock.withLock { answers[address] = asset } }

    /// The answer is the one of when it was asked.
    func fetch(_ server: String, _ address: String) async throws -> Asset {
        let (gate, error, answer) = lock.withLock {
            questions.append("\(server) \(address)")
            running += 1
            greatest = max(greatest, running)
            return (gates[address], errors[address], answers[address])
        }
        defer { lock.withLock { running -= 1 } }
        await gate?.pass()
        if let error { throw error }
        return answer ?? Records.asset("\(server) \(address)")
    }
}

/// Makes the text of the bytes the picture.
private final class FakeDecoder: @unchecked Sendable {
    private let lock = NSLock()
    private var seen: [Int] = []
    private var onMain = false
    private var refused: Set<String> = []
    private var gate: Gate?

    /// The sizes asked for, in order.
    var sizes: [Int] { lock.withLock { seen } }
    var wasOnMain: Bool { lock.withLock { onMain } }

    func refuse(_ text: String) { lock.withLock { _ = refused.insert(text) } }

    func hold(at gate: Gate) { lock.withLock { self.gate = gate } }

    private func isOnMain() -> Bool { Thread.isMainThread }

    func decode(_ asset: Asset, _ pixels: Int) async -> String? {
        let isMain = isOnMain()
        let text = String(decoding: asset.bytes, as: UTF8.self)
        let (gate, isRefused) = lock.withLock {
            seen.append(pixels)
            if isMain { onMain = true }
            return (self.gate, refused.contains(text))
        }
        await gate?.pass()
        return isRefused ? nil : text
    }
}
