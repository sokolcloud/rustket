import RustketCore
import XCTest

@testable import RustketKit

final class RowBuilderTests: XCTestCase {
    private func looks(_ lines: TimelineLines) -> [Int] { lines.lines.filter(\.isMessage).map(\.look) }

    func testRowsByRevision() async {
        let builder = RowBuilder()
        let setting = Records.setting()
        _ = await builder.build(
            Records.timeline([Records.message("a"), Records.message("b")]), divider: nil, in: setting)
        let made = await builder.build(
            Records.timeline([Records.message("b", revision: 2), Records.message("c")]), divider: nil, in: setting)
        // Those that are gone are forgotten.
        let rows = await builder.rows
        XCTAssertEqual(rows.mapValues(\.revision), ["b": 2, "c": 1])
        guard case .message(let row)? = made.items["m:b"] else { return XCTFail("no row") }
        XCTAssertEqual(row.revision, 2)
        XCTAssertEqual(made.lines.filter(\.isMessage).map(\.revision), [2, 1])
    }

    /// With another context a row may be higher at the same revision.
    func testAnotherContextIsAnotherLook() async {
        let builder = RowBuilder()
        let timeline = Records.timeline([Records.message("a"), Records.message("b")])
        let first = looks(await builder.build(timeline, divider: nil, in: Records.setting()))
        let same = looks(await builder.build(timeline, divider: nil, in: Records.setting()))
        let other = looks(await builder.build(timeline, divider: nil, in: Records.setting(Records.context(1))))
        XCTAssertEqual(first, same)
        XCTAssertEqual(Set(first).count, 1)
        XCTAssertTrue(Set(first).isDisjoint(with: other))
    }

    /// The body above the rows says already why nothing can be read.
    func testAnotherContextBuildsTheRowsAnew() async {
        let builder = RowBuilder()
        let timeline = Records.timeline([Records.message("a", body: .encrypted(reason: .locked))])
        var said: [[String]] = []
        let account = Encryption.passphraseNeeded(lastWrong: false)
        for context in [RowRecords.context(), RowRecords.context(body: .enterPassphrase)] {
            let made = await builder.build(
                timeline, keys: account, divider: nil, in: Records.setting(context))
            guard case .message(let row)? = made.items["m:a"] else { return XCTFail("no row") }
            said.append(strings(in: row.face(startsGroup: true)))
        }
        XCTAssertFalse(said[0] == said[1])
    }

    /// The line in place of the field changes, and the message does not.
    func testAnotherLineBuildsWhatWaitsAnew() async {
        let builder = RowBuilder()
        let rows: @Sendable (RoomHeader) -> RowContext = {
            RowContext($0, formats: RowRecords.formats(), texts: .english, me: "maya", now: Records.noon)
        }
        let setting = TimelineSetting(zone: .gmt, now: { Records.noon }, rows: rows)
        let row = Records.message(
            "a", body: RowRecords.plain("words"), mine: true, delivery: .waiting(reason: .roomKey))
        var said: [String?] = []
        for sending in [SendEncryption.agreed, .encrypted, .agreed] {
            let header = Records.header(encrypted: sending == .encrypted, sending: sending)
            let made = await builder.build(Records.timeline([row], header: header), divider: nil, in: setting)
            guard case .message(let row)? = made.items["m:a"] else { return XCTFail("no row") }
            said.append(row.face(startsGroup: true).failed?.text)
        }
        let texts = [L10n.cache_waiting_key_plain, L10n.cache_waiting_key, L10n.cache_waiting_key_plain]
        XCTAssertEqual(said, texts.map(Texts.english.resolve))
    }

    func testNothingOfTheRowsIsPrinted() async {
        let builder = RowBuilder()
        _ = await builder.build(
            Records.timeline([Records.message("Word-4kX", text: "Word-4kX")]), divider: nil, in: Records.setting())
        var printed = "\(builder)" + String(reflecting: builder)
        dump(builder, to: &printed)
        XCTAssertFalse(printed.contains("Word-4kX"))
    }

    private func plain(_ count: Int) -> [MessageRow] {
        (0..<count).map {
            Records.message(
                "\($0)", at: Int64($0) * 540_000, body: RowRecords.plain("A line of a message that says little."))
        }
    }

    private func report(_ what: String, _ times: [Duration]) -> Duration {
        let sorted = times.sorted()
        print("\(what): median \(sorted[sorted.count / 2]), worst \(sorted[sorted.count - 1])")
        return sorted[sorted.count / 2]
    }

    // These print the times of a release build: `swift test -c release` with this class alone. What they allow
    // is for a busy machine: only work that grows out of bounds takes that long.

    func testTheTimeOfAFirstPage() async {
        let rows = plain(50)
        var times: [Duration] = []
        for _ in 0..<20 {
            let builder = RowBuilder()
            times.append(
                await ContinuousClock().measure {
                    _ = await builder.build(Records.timeline(rows), divider: "9", in: Records.setting())
                })
        }
        XCTAssertLessThan(report("first view of 50 rows", times), .seconds(10))
    }

    /// From the observer's call to the view on the main actor.
    @MainActor
    func testTheTimeOfOneChangeInALongRoom() async throws {
        let account = FakeAccount()
        let tracker = CallTracker()
        let model = RoomModel(chat: Chat(rid: "general"), account: account, tracker: tracker, onGone: {}, log: { _ in })
        model.draw(in: Records.setting())
        var rows = plain(1000)
        try await waitUntil("open") { model.phase == .open && model.view.number > 0 }
        let room = try XCTUnwrap(account.opened.first)
        try room.publish(Records.timeline(rows))
        try await waitUntil("drawn") { model.view.lines.count > 1000 }
        var times: [Duration] = []
        for revision in 2..<22 {
            rows[500] = Records.message(
                "500", at: rows[500].tsMs, revision: UInt64(revision), body: RowRecords.plain("Another line."))
            let timeline = Records.timeline(rows)
            let number = model.view.number
            let start = ContinuousClock.now
            try room.publish(timeline)
            while model.view.number == number { await Task.yield() }
            times.append(ContinuousClock.now - start)
        }
        model.close()
        await tracker.idle()
        XCTAssertLessThan(report("one change in 1000 rows", times), .seconds(10))
    }
}
