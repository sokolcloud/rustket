import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// Pictures of a room's page in each of its states, for a person to look at: written into the folder that
/// `RUSTKET_ROW_PICTURES` names, and skipped without it.
@MainActor
final class RoomScreenPicturesTests: XCTestCase {
    private struct Look {
        let name: String
        let language: TextLanguage
        let room, person, words, typing: String
        let style: UIUserInterfaceStyle
        let size: UIContentSizeCategory
    }

    private let looks = [
        Look(
            name: "light-en", language: .en, room: "Release notes", person: "Maya Lindqvist",
            words: "The build is green again, and the notes are in the usual place.", typing: "Leo is typing…",
            style: .light, size: .large),
        Look(
            name: "dark-ru", language: .ru, room: "Согласование технической документации отдела",
            person: "Екатерина Воробьёва", words: "Сборка снова зелёная, а заметки лежат там же, где и всегда.",
            typing: "Екатерина Воробьёва, Александр Константинопольский и ещё трое печатают…", style: .dark,
            size: .extraExtraExtraLarge),
        Look(
            name: "largest-th", language: .th, room: "บันทึกของรุ่น", person: "ณัฐธิดา ศรีสุวรรณ",
            words: "การสร้างผ่านแล้วและบันทึกอยู่ที่เดิม", typing: "ณัฐธิดา กำลังพิมพ์…", style: .light,
            size: .accessibilityExtraExtraExtraLarge),
    ]

    private var stage: RoomStage!

    override func tearDown() async throws {
        try await stage?.close()
        stage = nil
    }

    func testStates() async throws {
        guard let folder = ProcessInfo.processInfo.environment["RUSTKET_ROW_PICTURES"], !folder.isEmpty else {
            throw XCTSkip("no folder for the pictures")
        }
        for look in looks {
            let pictures = try await pictures(look)
            let data = try XCTUnwrap(sheet(pictures).pngData())
            try data.write(to: URL(fileURLWithPath: folder).appendingPathComponent("room-\(look.name).png"))
        }
    }

    /// The bar of the unread messages and the button to the newest one, with what else can stand there.
    func testReading() async throws {
        guard let folder = ProcessInfo.processInfo.environment["RUSTKET_ROW_PICTURES"], !folder.isEmpty else {
            throw XCTSkip("no folder for the pictures")
        }
        for look in looks {
            let pictures = try await reading(look)
            let data = try XCTUnwrap(sheet(pictures).pngData())
            try data.write(to: URL(fileURLWithPath: folder).appendingPathComponent("reading-\(look.name).png"))
        }
    }

    /// What stands in the composer. The keyboard is a window of its own: its place is empty here.
    func testComposer() async throws {
        guard let folder = ProcessInfo.processInfo.environment["RUSTKET_ROW_PICTURES"], !folder.isEmpty else {
            throw XCTSkip("no folder for the pictures")
        }
        for look in looks {
            let pictures = try await composer(look)
            let data = try XCTUnwrap(sheet(pictures).pngData())
            try data.write(to: URL(fileURLWithPath: folder).appendingPathComponent("composer-\(look.name).png"))
        }
    }

    private func composer(_ look: Look) async throws -> [UIImage] {
        stage = try await RoomStage(
            look.language, rooms: [Records.row(RoomStage.rid, name: look.room)], size: look.size, style: look.style)
        var pictures: [UIImage] = []
        func shoot() async throws {
            try await Task.sleep(for: .seconds(1))
            pictures.append(stage.picture())
        }
        // At the largest text there is no list beside the keyboard.
        func publish(_ timeline: TimelineSnapshot, in room: FakeRoom) async throws {
            try room.publish(timeline)
            try await waitUntil("the header") { self.stage.model?.header == timeline.header }
        }
        func timeline(_ send: SendAvailability = .allowed, sending: SendEncryption = .off, locked: Bool = false)
            -> TimelineSnapshot
        {
            let rows = (0..<12).map { number in
                RowRecords.row(
                    locked && number == 11 ? .encrypted(reason: .locked) : RowRecords.plain(look.words),
                    author: RowRecords.author(look.person)
                ).named("\(number)", atMs: RowRecords.at + Int64(number) * 60_000, followsPrevious: number % 3 != 0)
            }
            return Records.timeline(rows, version: 9).with(
                header: Records.header(look.room, send: send, sending: sending))
        }
        let room = try await stage.open(Records.timeline(name: look.room))
        try await shoot()
        let page = try XCTUnwrap(stage.page)
        page.field.becomeFirstResponder()
        try await shoot()
        try await publish(timeline(locked: true), in: room)
        try await shoot()
        room.onSend { _ in throw FfiError.MessageTooLong(max: 5000) }
        page.field.insertText(look.words)
        page.sendButton.sendActions(for: .primaryActionTriggered)
        try await shoot()
        let gate = Gate()
        room.onSend { _ in await gate.pass() }
        page.field.insertText(".")
        page.sendButton.sendActions(for: .primaryActionTriggered)
        page.field.insertText(look.words)
        try await Task.sleep(for: .seconds(2))
        try await shoot()
        gate.open()
        try await waitUntil("sent") { room.snapshot().rows.count == 13 }
        try await publish(timeline(.askUnencrypted(why: .roomOff, keyLocked: false)), in: room)
        try await shoot()
        try await stage.turn(.landscapeRight)
        try await shoot()
        try await stage.turn(.portrait)
        try await publish(timeline(.readOnly, locked: true), in: room)
        try await shoot()
        page.field.write("", version: page.field.version + 1)
        try await publish(timeline(sending: .agreed), in: room)
        try await shoot()
        try await stage.close()
        stage = nil
        return pictures
    }

    private func reading(_ look: Look) async throws -> [UIImage] {
        let row = Records.row(
            RoomStage.rid, name: look.room, kind: .direct,
            indicator: Indicator(count: 1234, variant: nil, dot: false, highlighted: false, marked: false))
        stage = try await RoomStage(look.language, rooms: [row], size: look.size, style: look.style)
        var pictures: [UIImage] = []
        func shoot() async throws {
            try await Task.sleep(for: .seconds(1))
            pictures.append(stage.picture())
        }
        func timeline(_ count: Int, _ version: UInt64, body: EncryptedBody? = nil) -> TimelineSnapshot {
            let rows = (0..<count).map { number in
                RowRecords.row(RowRecords.plain(look.words), author: RowRecords.author(look.person))
                    .named("\(number)", atMs: RowRecords.at + Int64(number) * 60_000, followsPrevious: number % 3 != 0)
            }
            return Records.timeline(
                rows, name: look.room, body: body, reading: .firstUnread, first: "2", version: version)
        }
        let room = try await stage.open(timeline(80, 1))
        try await shoot()
        let list = try XCTUnwrap(stage.controller)
        let scroll = try XCTUnwrap(list.view as? UICollectionView)
        scroll.contentOffset.y -= 900
        try await stage.publish(timeline(83, 2), in: room)
        try await shoot()
        stage.app.messages.post(L10n.mobile_room_no_app_for_link)
        try stage.connect(.offline)
        try await shoot()
        try await stage.turn(.landscapeRight)
        try await shoot()
        stage.app.messages.close(try XCTUnwrap(stage.app.messages.current).id)
        try stage.connect(.online)
        try await stage.publish(timeline(83, 3, body: .waitingKeys), in: room)
        try await shoot()
        try await stage.turn(.portrait)
        try await shoot()
        try await stage.close()
        stage = nil
        return pictures
    }

    private func pictures(_ look: Look) async throws -> [UIImage] {
        let row = Records.row(
            RoomStage.rid, name: look.room, kind: .private, marks: [.favorite, .encrypted], status: .online)
        stage = try await RoomStage(look.language, rooms: [row], size: look.size, style: look.style)
        var pictures: [UIImage] = []
        func shoot() async throws {
            // The page slides in.
            try await Task.sleep(for: .seconds(1))
            pictures.append(stage.picture())
        }
        let gate = Gate()
        stage.account.onOpen { _ in
            await gate.pass()
            throw FfiError.NotConnected
        }
        stage.app.open(.room(rid: RoomStage.rid))
        try await shoot()
        gate.open()
        try await waitUntil("the failure") { self.stage.model?.phase != .opening }
        try await shoot()
        stage.account.onOpen { _ in }
        stage.model?.retry()
        try await waitUntil("open") { self.stage.model?.phase == .open }
        let room = try XCTUnwrap(stage.account.opened.last)
        let header = Records.header(look.room).with(kind: .private)
        let empty = Records.timeline()
        try await stage.publish(empty.with(header: header.with(send: .notJoined)), in: room)
        try await shoot()
        for body in [EncryptedBody.enterPassphrase, .waitingKeys] {
            try await stage.publish(Records.timeline(name: look.room, body: body), in: room)
            try await shoot()
        }
        // Each with its type: in one expression this takes the compiler of Xcode 26.6 too long.
        let words: MessageBody = RowRecords.plain(look.words)
        let locked: MessageBody = .encrypted(reason: .locked)
        let person: Author = RowRecords.author(look.person)
        let rows = (0..<12).map { (number: Int) -> MessageRow in
            let time: Int64 = RowRecords.at + Int64(number) * 60_000
            let row: MessageRow = RowRecords.row(number % 5 == 4 ? locked : words, author: person)
            return row.named("\(number)", atMs: time, followsPrevious: number % 3 != 0)
        }
        try await stage.publish(Records.timeline(rows, name: look.room, body: .savePassphrase), in: room)
        try await shoot()
        let full = Records.timeline(rows)
        let direct = header.with(kind: .direct, send: .readOnly, dmStatus: .away)
        try await stage.publish(
            full.with(typing: L10n.mobile_text(text: look.typing), header: direct), in: room)
        try await shoot()
        stage.app.messages.post(L10n.mobile_room_no_app_for_link)
        try await shoot()
        stage.app.messages.close(try XCTUnwrap(stage.app.messages.current).id)
        try stage.connect(.offline, saved: SavedData(atMs: 1_797_000_000_000))
        try await waitUntil("the strip") { self.stage.app.accounts[0].strip.isShown }
        try await shoot()
        try await stage.turn(.landscapeRight)
        try await shoot()
        try await stage.turn(.portrait)
        try room.end(.signedOut)
        try await shoot()
        try await stage.close()
        stage = nil
        return pictures
    }

    private func sheet(_ pictures: [UIImage]) -> UIImage {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1.4
        var (x, places): (CGFloat, [CGFloat]) = (0, [])
        for picture in pictures {
            places.append(x)
            x += picture.size.width + 12
        }
        // Two rows of them.
        let half = places[pictures.count / 2]
        let height = pictures.map(\.size.height).max() ?? 0
        return UIGraphicsImageRenderer(
            size: CGSize(width: max(half, x - half), height: 2 * height + 12), format: format
        )
        .image { context in
            UIColor.orange.setFill()
            context.fill(CGRect(x: 0, y: 0, width: x, height: 2 * height + 12))
            for (picture, place) in zip(pictures, places) {
                picture.draw(at: place < half ? CGPoint(x: place, y: 0) : CGPoint(x: place - half, y: height + 12))
            }
        }
    }
}
