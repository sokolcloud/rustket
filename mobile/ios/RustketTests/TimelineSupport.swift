import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

extension MessageRow {
    /// The same message under another name.
    func named(
        _ id: String, revision: UInt64 = 1, atMs: Int64? = nil, followsPrevious: Bool = false
    ) -> MessageRow {
        MessageRow(
            id: id, revision: revision, tsMs: atMs ?? tsMs, author: author, body: body, edited: edited, thread: thread,
            tmid: tmid, inThread: inThread, attachments: attachments, moreAttachments: moreAttachments,
            partHidden: partHidden, reactions: reactions, moreReactions: moreReactions, delivery: delivery,
            ephemeral: ephemeral, encrypted: encrypted, collapsed: collapsed, call: call,
            followsPrevious: followsPrevious, maybeSent: maybeSent, openLock: openLock, lostWithApp: lostWithApp)
    }
}

extension TimelineDrawing {
    @MainActor
    static func made(_ language: TextLanguage = .en, acts: TimelineActs? = nil) -> TimelineDrawing {
        TimelineDrawing(
            texts: Texts(directory: KitFiles.strings, language: language) { XCTFail($0) },
            formats: RoomFormats(
                language, zone: .gmt, phone: Locale(identifier: "en_GB"), calendar: Calendar(identifier: .gregorian)),
            acts: acts ?? TimelineActs())
    }

    func context(me: String? = "maya") -> RowContext {
        RowContext(
            RowRecords.header(), formats: formats.rows, texts: texts, me: me,
            now: Date(timeIntervalSince1970: Double(RowRecords.at) / 1000))
    }
}

/// What a message of 1 to 40 lines is made of, some with a picture, some with a header.
struct MadeRow {
    let number: Int
    var revision: UInt64 = 1
    var lines: Int
    var hasFile: Bool
    var startsGroup: Bool
    var isRich = false
    var isOpen = false

    var id: String { TimelineLines.id(ofMessage: "\(number)") }

    /// Nil: the line is no message.
    static func number(_ id: String) -> Int? { id.hasPrefix("m:") ? Int(id.dropFirst(2)) : nil }

    init(_ number: Int) {
        self.number = number
        // The same for each number, without an order that one sees.
        let mix = (number &* 7919 &+ 104_729) % 1000
        lines = mix % 17 == 0 ? 20 + mix % 21 : 1 + mix % 4
        hasFile = mix % 11 == 0
        startsGroup = number % 3 == 0
    }

    var line: TimelineLine {
        TimelineLine(
            id: id, revision: revision, look: isOpen ? 1 : 0, atMs: Int64(number) * 1000, startsGroup: startsGroup)
    }

    private var text: String {
        // Every third line is wider than the screen.
        (0..<max(1, isOpen ? lines + 6 : lines)).map { row in
            "\(number).\(row) some words"
                + ((number + row) % 3 == 0 ? String(repeating: " and more", count: 6 + number % 5) : "")
        }.joined(separator: "\n")
    }

    private var body: MessageBody {
        guard isRich else { return RowRecords.plain(text) }
        // Thai has no spaces between its words.
        let thai = number % 4 == 0 ? "ข้อความภาษาไทยที่ยาวพอสำหรับหลายบรรทัดและมีสระกับวรรณยุกต์ซ้อนกันที่นี่ปู่ญี่ปุ่น " : ""
        return RowRecords.rich(
            RowRecords.block(
                .paragraph, RowRecords.span("\(number) bold words, ", bold: true),
                RowRecords.span("a link", link: "https://example.org/\(number)"),
                RowRecords.span(" and " + thai + String(repeating: "more words that wrap ", count: 1 + number % 9))),
            RowRecords.block(.paragraph, quote: UInt8(number % 6), RowRecords.span("quoted words that wrap too")))
    }

    func value(_ context: RowContext) -> RowValue {
        let row = RowRecords.row(body, attachments: hasFile ? [RowRecords.image()] : [])
        return RowValue(row.named("\(number)", revision: revision, atMs: Int64(number) * 1000), in: context)
    }
}

/// A room of made messages in the app's list, drawn with the app's own rows.
@MainActor
final class MadeRoom {
    private(set) var rows: [MadeRow]
    private(set) var view = RustketKit.TimelineView.empty
    private(set) var drawing = TimelineDrawing.made()
    /// The numbers with which the list told of its top.
    private(set) var tops: [Int] = []
    private(set) var left: [(TimelineHold?, UInt64)] = []
    var epoch: UInt64 = 1
    var top = TopState.more { didSet { topRevision += 1 } }
    var end: RoomEnd?
    /// A day over every fifth message.
    var hasDays = false { didSet { show() } }
    private var topRevision: UInt64 = 0
    private var values: [String: (revision: UInt64, isOpen: Bool, value: RowValue)] = [:]
    let controller: TimelineController

    init(_ numbers: Range<Int>, change: ((inout MadeRow) -> Void)? = nil) {
        rows = numbers.map(MadeRow.init)
        if let change { for index in rows.indices { change(&rows[index]) } }
        controller = TimelineController(drawing)
        // The oldest message that is loaded always has a name.
        if !rows.isEmpty { rows[0].startsGroup = true }
        controller.topShown = { [weak self] in self?.tops.append($0) }
        controller.leaves = { [weak self] in self?.left.append(($0, $1)) }
        show()
    }

    func value(_ row: MadeRow) -> RowValue {
        if let known = values[row.id], known.revision == row.revision, known.isOpen == row.isOpen { return known.value }
        let value = row.value(drawing.context())
        values[row.id] = (row.revision, row.isOpen, value)
        return value
    }

    func show(tapped: String? = nil) {
        var items = Dictionary(uniqueKeysWithValues: rows.map { ($0.id, TimelineItem.message(value($0))) })
        let lines = rows.flatMap { row in
            guard hasDays, row.number % 5 == 0 else { return [row.line] }
            let day = TimelineLine(id: "d:\(row.number)", atMs: row.line.atMs, isMessage: false)
            items[day.id] = .day(.today)
            return [day, row.line]
        }
        view = RustketKit.TimelineView(
            epoch: epoch, number: view.number + 1, viewing: 1,
            lines: [TimelineLine(id: TimelineLines.top, revision: topRevision, atMs: 0, isMessage: false)]
                + lines,
            items: items, top: (top, false), tapped: tapped)
        controller.show(view, drawing, end: end)
    }

    func draw(in drawing: TimelineDrawing) {
        self.drawing = drawing
        controller.show(view, drawing, end: end)
    }

    func change(tapped: String? = nil, _ change: (inout [MadeRow]) -> Void) {
        change(&rows)
        show(tapped: tapped)
    }

    func change(_ id: String, tapped: Bool = false, _ change: (inout MadeRow) -> Void) {
        guard let index = rows.firstIndex(where: { $0.id == id }) else { return }
        change(&rows[index])
        rows[index].revision += 1
        show(tapped: tapped ? id : nil)
    }

    func toggle(_ id: String) { change(id, tapped: true) { $0.isOpen.toggle() } }

    /// Older ones; the oldest so far loses its header when it goes on in a group.
    func page(_ count: Int = 50) {
        guard let first = rows.first else { return }
        change { rows in
            rows[0].startsGroup = MadeRow(first.number).startsGroup
            rows[0].revision += 1
            var older = (first.number - count..<first.number).map(MadeRow.init)
            for index in older.indices { older[index].isRich = first.isRich }
            older[0].startsGroup = true
            rows.insert(contentsOf: older, at: 0)
        }
    }

    func append() {
        change { rows in rows.append(MadeRow((rows.last?.number ?? 0) + 1)) }
    }
}
