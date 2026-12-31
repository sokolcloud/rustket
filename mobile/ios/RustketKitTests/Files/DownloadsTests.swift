import Foundation
import Observation
import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class DownloadsTests: XCTestCase {
    private let account = FakeAccount()
    private let tracker = CallTracker()
    private let clock = ManualClock()
    private let disk = FakeDisk()
    private let log = FakeLog()
    private let gate = Gate()
    private var downloads: Downloads!

    override func setUp() async throws {
        let log = log
        downloads = Downloads(
            calls: account, tracker: tracker, clock: clock.model, disk: disk, log: { log.write($0) })
    }

    override func tearDown() async throws {
        gate.open()
        downloads.close()
        try await waitUntil("every call back") { tracker.running == 0 }
    }

    private func file(_ address: String = "/secret/a", name: String? = "secret.pdf") -> MessageFile {
        MessageFile(number: 0, kind: .other, address: address, name: name, type: nil, bytes: nil)
    }

    private nonisolated static func done(_ type: String? = "application/pdf") -> DownloadedFile {
        DownloadedFile(path: "/core/secret", contentType: type, size: 10)
    }

    private static let local = LocalFile(path: "/core/secret", type: "application/pdf", bytes: 10)

    /// Each waits at the gate and then is there.
    private func hold() {
        account.onDownload { [gate, disk] _ in
            await gate.pass()
            disk["/core/secret"] = Data([1])
            return Self.done()
        }
    }

    private func begun(_ count: Int = 1) async throws {
        try await waitUntil("asked") { account.downloads.count >= count }
        XCTAssertEqual(account.downloads.count, count)
    }

    private func say(_ done: UInt64, _ total: UInt64?, to index: Int = 0) throws {
        try account.downloads[index].listener.onProgress(done: done, total: total)
    }

    private func isRunning(_ state: DownloadState) -> Bool { if case .running = state { true } else { false } }

    private func waitFor(_ state: DownloadState, _ file: MessageFile? = nil, line: UInt = #line) async throws {
        let file = file ?? self.file()
        try await waitUntil("the state of line \(line)") { downloads.state(of: file) == state }
    }

    func testWhoeverAsksThereIsOneWithOneState() async throws {
        hold()
        XCTAssertEqual(downloads.state(of: file()), .idle)
        downloads.start(file())
        downloads.start(file(name: "other"))
        downloads.look(file(), most: 1)
        XCTAssertEqual(downloads.state(of: file()), .running(done: 0, total: nil))
        XCTAssertEqual(downloads.state(of: file("/secret/b")), .idle)
        try await begun()
        XCTAssertNil(account.downloads[0].most)
        XCTAssertEqual(account.downloads[0].name, "secret.pdf")
        try say(3, 10)
        try await waitFor(.running(done: 3, total: 10))
        gate.open()
        try await waitFor(.there(Self.local))
        downloads.start(file())
        downloads.look(file(), most: 1)
        try await quietWindow(0.05)
        try await begun()
    }

    func testOnlyWhoShowsADownloadIsDrawnForItsWords() async throws {
        hold()
        let (one, other) = (file("/secret/a"), file("/secret/b"))
        downloads.start(one)
        downloads.start(other)
        try await begun(2)
        let draws = Tally()
        func follow(_ file: MessageFile, _ count: Tally) {
            withObservationTracking {
                _ = downloads.state(of: file)
            } onChange: {
                count.add()
            }
        }
        follow(other, draws)
        let own = Tally()
        follow(one, own)
        let index = try XCTUnwrap(account.downloads.firstIndex { $0.url == "/secret/a" })
        try say(3, 10, to: index)
        try await waitUntil("drawn") { own.value == 1 }
        XCTAssertEqual(draws.value, 0)
    }

    /// Its row looked at it before it was begun, and another user signs in.
    func testAnIdleOneIsDrawnAfterTheEndOfASession() async throws {
        let draws = Tally()
        withObservationTracking {
            _ = downloads.state(of: file())
        } onChange: {
            draws.add()
        }
        downloads.drop()
        XCTAssertEqual(draws.value, 1)
    }

    /// It was too large for the viewer, and a person has loaded it.
    func testTooLargeIsForgottenOnceItIsLoaded() async throws {
        account.onDownload { _ in throw FfiError.Refused(refusal: .fileTooLarge) }
        downloads.look(file(), most: 5)
        try await waitUntil("too large") { downloads.isOverLimit(file()) }
        hold()
        gate.open()
        downloads.start(file())
        try await waitFor(.there(Self.local))
        XCTAssertFalse(downloads.isOverLimit(file()))
    }

    func testTenWordsASecondAreDrawnAndTheNewestIsNotLost() async throws {
        hold()
        downloads.start(file())
        try await begun()
        try say(1, 100)
        try await waitFor(.running(done: 1, total: 100))
        for done in 2...50 { try say(UInt64(done), 100) }
        try await waitUntil("the pause") { clock.waits == [Downloads.pause] }
        XCTAssertEqual(downloads.state(of: file()), .running(done: 1, total: 100))
        try say(51, 100)
        try await quietWindow(0.05)
        XCTAssertEqual(downloads.state(of: file()), .running(done: 1, total: 100))
        clock.advance(by: Downloads.pause)
        try await waitFor(.running(done: 51, total: 100))
    }

    /// Whatever comes while the main actor is busy, one hop is on its way.
    func testTheEarHopsOnceForMany() async throws {
        let heard = Tally()
        let hops = Tally()
        var last: UInt64 = 0
        let ear = DownloadEar(
            hop: { work in
                hops.add()
                Task { @MainActor in work() }
            },
            tell: { done, _ in
                heard.add()
                last = done
            })
        for done in 1...1000 { try ear.onProgress(done: UInt64(done), total: nil) }
        XCTAssertEqual(heard.value, 0)
        try await waitUntil("heard") { last == 1000 }
        try await quietWindow(0.05)
        XCTAssertEqual(heard.value, 1)
        XCTAssertEqual(hops.value, 1)
        ear.cancel()
        XCTAssertThrowsError(try ear.onProgress(done: 1, total: nil)) { XCTAssertEqual($0 as? FfiError, .Cancelled) }
    }

    func testACancelIsSilentAndTakesEffectAtTheNextWord() async throws {
        hold()
        downloads.start(file())
        // Before its first word.
        downloads.cancel(file())
        XCTAssertEqual(downloads.state(of: file()), .idle)
        try await begun()
        XCTAssertThrowsError(try say(0, 10)) { XCTAssertEqual($0 as? FfiError, .Cancelled) }
        // The one before has not ended yet, and what comes of it is thrown away.
        account.onDownload { [disk] _ in
            disk["/core/secret"] = Data([1])
            return Self.done("text/plain")
        }
        downloads.start(file())
        let next = LocalFile(path: "/core/secret", type: "text/plain", bytes: 10)
        try await waitFor(.there(next))
        gate.open()
        try await waitUntil("every call back") { tracker.running == 0 }
        try await quietWindow(0.05)
        XCTAssertEqual(downloads.state(of: file()), .there(next))
        XCTAssertEqual(log.lines, [])
        // The core says so too.
        account.onDownload { _ in throw FfiError.Cancelled }
        downloads.start(file("/secret/b"))
        try await waitFor(.idle, file("/secret/b"))
        XCTAssertEqual(log.lines, [])
    }

    func testAFailedOneBeginsAgainOnlyWhenAsked() async throws {
        account.onDownload { _ in throw FfiError.Network(reason: "secret") }
        downloads.start(file())
        let failure = DownloadFailure(FfiError.Network(reason: "secret"))
        try await waitFor(.failed(failure))
        XCTAssertTrue(failure.mayPass)
        XCTAssertEqual(log.lines, ["file not loaded: network"])
        try await quietWindow(0.05)
        try await begun()
        XCTAssertEqual(clock.waits, [])
        downloads.start(file())
        try await waitUntil("asked again") { account.downloads.count == 2 }
    }

    func testAFileThatIsGoneFromTheDiskIsAskedForAgain() async throws {
        hold()
        gate.open()
        downloads.start(file())
        try await waitFor(.there(Self.local))
        XCTAssertTrue(downloads.isThere(file()))
        disk["/core/secret"] = nil
        XCTAssertFalse(downloads.isThere(file()))
        downloads.start(file())
        try await waitUntil("asked again") { account.downloads.count == 2 }
        try await waitFor(.there(Self.local))
    }

    func testNothingStaysOfASession() async throws {
        hold()
        downloads.start(file())
        try await begun()
        disk["/core/secret"] = Data([1])
        downloads.drop()
        XCTAssertEqual(downloads.state(of: file()), .idle)
        XCTAssertThrowsError(try say(5, 10))
        gate.open()
        try await waitUntil("every call back") { tracker.running == 0 }
        try await quietWindow(0.05)
        XCTAssertEqual(downloads.state(of: file()), .idle)
        // The next session loads anew.
        downloads.start(file())
        try await waitFor(.there(Self.local))
        downloads.drop()
        XCTAssertEqual(downloads.state(of: file()), .idle)
        XCTAssertFalse(downloads.isThere(file()))
    }

    func testAfterTheEndNothingIsAskedFor() async throws {
        let account = FakeAccount("own")
        weak var calls: FakeAccount?
        var made: Downloads? = Downloads(calls: account, tracker: tracker, disk: disk, log: { _ in })
        do {
            let short = FakeAccount("short")
            calls = short
            made = Downloads(calls: short, tracker: tracker, disk: disk, log: { _ in })
        }
        XCTAssertNotNil(calls)
        made?.close()
        XCTAssertNil(calls, "the core is let go of")
        made?.start(file())
        XCTAssertEqual(made?.state(of: file()), .idle)
        XCTAssertEqual(tracker.running, 0)
    }

    func testTheViewersOwnIsGivenUpUnlessAPersonWantsItToo() async throws {
        hold()
        downloads.look(file(), most: 100)
        downloads.giveUp(file())
        XCTAssertEqual(downloads.state(of: file()), .idle)
        try await begun()
        XCTAssertEqual(account.downloads[0].most, 100)
        downloads.look(file("/secret/b"), most: 100)
        downloads.start(file("/secret/b"))
        downloads.giveUp(file("/secret/b"))
        XCTAssertTrue(isRunning(downloads.state(of: file("/secret/b"))))
    }

    /// For the row a limit of the viewer is no failure.
    func testALimitIsTheViewersAlone() async throws {
        let tooLarge = FfiError.Refused(refusal: .fileTooLarge)
        account.onDownload { [gate] ask in
            if ask.most == nil { return Self.done() }
            await gate.pass()
            throw tooLarge
        }
        downloads.look(file("/secret/b"), most: 100)
        downloads.start(file("/secret/b"))
        downloads.look(file(), most: 100)
        gate.open()
        try await waitUntil("refused") { downloads.isOverLimit(file()) }
        XCTAssertEqual(downloads.state(of: file()), .idle)
        XCTAssertEqual(log.lines, [])
        // A person wanted the other one whole meanwhile.
        try await waitFor(.there(Self.local), file("/secret/b"))
        let count = account.downloads.count
        downloads.look(file(), most: 100)
        XCTAssertEqual(downloads.state(of: file()), .idle)
        XCTAssertEqual(account.downloads.count, count)
        downloads.start(file())
        try await waitFor(.there(Self.local))
        // A refusal without a limit of ours is one.
        account.onDownload { _ in throw tooLarge }
        downloads.start(file("/secret/c"))
        try await waitFor(.failed(DownloadFailure(tooLarge)), file("/secret/c"))
    }

    func testALostKeyTakesTheAddressAgainOnce() async throws {
        let lost = FfiError.Refused(refusal: .fileKeyMissing)
        account.onDownload { ask in
            if ask.url == "/secret/new" { return Self.done() }
            throw lost
        }
        downloads.start(file(), fresh: { self.file("/secret/new") })
        try await waitFor(.there(Self.local), file("/secret/new"))
        XCTAssertEqual(downloads.state(of: file()), .idle)
        // The same address, or none, is no other one.
        for (address, fresh) in [("/secret/c", file("/secret/c")), ("/secret/d", nil)] {
            downloads.start(file(address), fresh: { fresh })
            try await waitFor(.failed(DownloadFailure(lost)), file(address))
        }
        // And once only.
        var number = 0
        downloads.start(
            file("/secret/e"),
            fresh: {
                number += 1
                return self.file("/secret/e\(number)")
            })
        try await waitFor(.failed(DownloadFailure(lost)), file("/secret/e1"))
        XCTAssertEqual(number, 1)
    }

    func testAnEndlessNameIsNotGivenAndNoAddressIsNothing() async throws {
        downloads.start(file(name: String(repeating: "x", count: 5000)))
        try await begun()
        XCTAssertNil(account.downloads[0].name)
        downloads.start(file(""))
        XCTAssertEqual(downloads.state(of: file("")), .idle)
        try await quietWindow(0.05)
        try await begun()
    }

    func testNothingIsPrinted() async throws {
        hold()
        gate.open()
        downloads.start(file())
        try await waitFor(.there(Self.local))
        let ear = DownloadEar { _, _ in }
        let handed = HandedFile(
            number: 1, place: FilePlace(message: "secret", number: 0), how: .share(URL(fileURLWithPath: "/secret")),
            title: "secret")
        let values: [Any] = [
            downloads!, file(), downloads.state(of: file()), Self.local, ear, handed, handed.how, handed.place,
            DownloadState.failed(DownloadFailure(FfiError.Server(reason: "secret"))),
        ]
        for (index, value) in values.enumerated() {
            var printed = "\(value)" + String(reflecting: value)
            dump(value, to: &printed)
            XCTAssertFalse(printed.contains("secret"), "value \(index)")
        }
    }
}

/// Counts from any thread.
final class Tally: @unchecked Sendable {
    private let lock = NSLock()
    private var number = 0

    var value: Int { lock.withLock { number } }

    func add() { lock.withLock { number += 1 } }
}
