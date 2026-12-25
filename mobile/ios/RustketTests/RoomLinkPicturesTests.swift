import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// Pictures of what a link or a quote brings, and of "Mark rooms as read", for a person to look at: written into
/// the folder that `RUSTKET_ROW_PICTURES` names, and skipped without it.
@MainActor
final class RoomLinkPicturesTests: XCTestCase {
    private typealias R = RowRecords

    private struct Look {
        let name: String
        let language: TextLanguage
        let room, person, words, link: String
        let style: UIUserInterfaceStyle
        let size: UIContentSizeCategory
    }

    private let looks = [
        Look(
            name: "light-en", language: .en, room: "Release notes", person: "Maya Lindqvist",
            words: "The build is green again.", link: "the notes", style: .light, size: .large),
        Look(
            name: "dark-ru", language: .ru, room: "Заметки к выпуску", person: "Екатерина Воробьёва",
            words: "Сборка снова зелёная.", link: "заметки", style: .dark, size: .large),
        Look(
            name: "largest-th", language: .th, room: "บันทึกของรุ่น", person: "ณัฐธิดา ศรีสุวรรณ",
            words: "การสร้างผ่านแล้ว", link: "บันทึก", style: .light, size: .accessibilityExtraExtraExtraLarge),
    ]

    private var stage: RoomStage!

    override func setUp() async throws { try Ear.listen() }

    override func tearDown() async throws {
        try await stage?.close()
        stage = nil
    }

    private func rows(_ look: Look) -> [MessageRow] {
        (0..<20).map { number in
            let words = TextBlock(
                kind: .paragraph, quoteDepth: 0,
                spans: [R.span(look.words + " "), R.span(look.link, link: "https://a.example.com/channel/x?msg=3")])
            let quotes = [
                R.quote(author: look.person, text: look.words), R.quote(author: "Leo", text: look.words, id: nil),
            ]
            return R.row(
                .rich(text: RichText(blocks: [words]), textCut: false), author: R.author(look.person),
                edited: number == 17, attachments: number == 17 ? quotes : []
            )
            .named("\(number)", atMs: R.at + Int64(number) * 60_000, followsPrevious: false)
        }
    }

    func testLinks() async throws {
        guard let folder = ProcessInfo.processInfo.environment["RUSTKET_ROW_PICTURES"], !folder.isEmpty else {
            throw XCTSkip("no folder for the pictures")
        }
        for look in looks {
            var count = 0
            func shoot() async throws {
                try await Task.sleep(for: .seconds(1))
                let data = try XCTUnwrap(stage.picture().pngData())
                count += 1
                try data.write(
                    to: URL(fileURLWithPath: folder).appendingPathComponent("links-\(look.name)-\(count).png"))
            }
            func turned() async throws {
                try await stage.turn(.landscapeRight)
                try await shoot()
                try await stage.turn(.portrait)
            }
            let row = Records.row(RoomStage.rid, name: look.room, kind: .private)
            stage = try await RoomStage(look.language, rooms: [row], size: look.size, style: look.style)
            stage.app.open(.account)
            try await waitUntil("the choice") { self.stage.app.readRule.marksOnOpen != nil }
            try await shoot()
            try await turned()
            stage.app.setPath([], for: "a")
            try await Task.sleep(for: .seconds(1))
            try await stage.open(Records.timeline(rows(look), name: look.room))
            try await Task.sleep(for: .seconds(1))
            let reading = try XCTUnwrap(stage.model).reading
            for isTurned in [false, true] {
                if isTurned { try await stage.turn(.landscapeRight) }
                reading.show("17")
                try await waitUntil("the light") { reading.lit != nil }
                try await shoot()
            }
            try await stage.turn(.portrait)
            let gate = Gate()
            stage.account.onLink { _ in LinkTarget(target: .name(name: "x"), messageId: "3") }
            stage.account.onTarget { _ in
                await gate.pass()
                return Records.timeline(rid: "outside", name: look.link, loaded: false, send: .notJoined)
            }
            let row17 = try XCTUnwrap(Ear.element("row.17", in: stage.window))
            try XCTUnwrap(row17.actions.first { $0.name.contains(look.link) }).act()
            try await waitUntil("the way") { self.stage.app.isOnTheWay }
            try await shoot()
            try await turned()
            gate.open()
            try await waitUntil("the other room") { self.stage.model?.unreadable != nil }
            try await shoot()
            try await turned()
            try await stage.close()
            stage = nil
        }
    }

    /// A quote in a quote, a link in the last line of the outer one, and a second quote after them.
    func testQuotesInQuotes() async throws {
        guard let folder = ProcessInfo.processInfo.environment["RUSTKET_ROW_PICTURES"], !folder.isEmpty else {
            throw XCTSkip("no folder for the pictures")
        }
        for style in [UIUserInterfaceStyle.light, .dark] {
            for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
                let words = RichText(blocks: [
                    R.block(.paragraph, R.span("The build is green again.")),
                    R.block(.paragraph, R.span("See "), R.span("the notes", link: "https://a.example.com/x")),
                ])
                let outer = Attachment(
                    depth: 0,
                    content: .quote(author: "Maya Lindqvist", avatarUrl: nil, tsMs: R.at, text: words, messageId: "1"))
                let quotes = [
                    outer, R.quote(author: "Leo", text: "Is it green?", id: "2", depth: 1),
                    R.quote(author: "Sam", text: "Yes.", id: "3"),
                ]
                let row = R.row(R.plain("Then we can ship it."), attachments: quotes)
                let title = Records.row(RoomStage.rid, name: "Release notes", kind: .private)
                stage = try await RoomStage(rooms: [title], size: size, style: style)
                try await stage.open(Records.timeline([row], name: "Release notes"))
                try await Task.sleep(for: .seconds(1))
                let data = try XCTUnwrap(stage.picture().pngData())
                let name = "quotes-\(style == .dark ? "dark" : "light")-\(size == .large ? "usual" : "largest").png"
                try data.write(to: URL(fileURLWithPath: folder).appendingPathComponent(name))
                try await stage.close()
                stage = nil
            }
        }
    }

    /// By itself: at the largest text it is far down on the page.
    func testChoice() async throws {
        guard let folder = ProcessInfo.processInfo.environment["RUSTKET_ROW_PICTURES"], !folder.isEmpty else {
            throw XCTSkip("no folder for the pictures")
        }
        for look in looks {
            stage = try await RoomStage(look.language, size: look.size, style: look.style)
            try await waitUntil("the choice") { self.stage.app.readRule.marksOnOpen != nil }
            let choice = ScrollView { ReadRuleChoice(rule: stage.app.readRule).padding(20) }
                .background(Color(.systemGroupedBackground))
                .environment(\.texts, stage.shown.texts)
            stage.window.rootViewController = UIHostingController(rootView: choice)
            for isTurned in [false, true] {
                if isTurned { try await stage.turn(.landscapeRight) }
                try await Task.sleep(for: .milliseconds(500))
                let data = try XCTUnwrap(stage.picture().pngData())
                let name = "choice-\(look.name)-\(isTurned ? "turned" : "upright").png"
                try data.write(to: URL(fileURLWithPath: folder).appendingPathComponent(name))
            }
            try await stage.close()
            stage = nil
        }
    }
}
