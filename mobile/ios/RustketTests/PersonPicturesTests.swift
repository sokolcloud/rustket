import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// Pictures of cards and reports, for a person to look at: written into the folder that `RUSTKET_ROW_PICTURES` names,
/// and skipped without it.
final class PersonPicturesTests: PersonPageTestCase {
    private struct Look {
        let name: String
        let language: TextLanguage
        let person, username, words: String
        let style: UIUserInterfaceStyle
        let size: UIContentSizeCategory
    }

    private static let english =
        "I look after the build and the notes. In the mornings I am in the workshop, and answer after lunch."
    private static let russian =
        "Слежу за сборкой и заметками. По утрам я в мастерской, отвечаю после обеда."
    private let looks = [
        Look(
            name: "light-en", language: .en, person: "Maya Lindqvist", username: "maya.lindqvist", words: english,
            style: .light, size: .large),
        Look(
            name: "dark-ru", language: .ru, person: "Екатерина Воробьёва", username: "ekaterina.vorobyova",
            words: russian, style: .dark, size: .large),
        Look(
            name: "largest-light-ru", language: .ru, person: "Екатерина Воробьёва", username: "ekaterina.vorobyova",
            words: russian, style: .light, size: .accessibilityExtraExtraExtraLarge),
        Look(
            name: "largest-dark-en", language: .en, person: "Maya Lindqvist", username: "maya.lindqvist",
            words: english, style: .dark, size: .accessibilityExtraExtraExtraLarge),
    ]

    private var pictures: [UIImage] = []

    private func shoot(_ wait: Duration = .seconds(1.1)) async throws {
        try await Task.sleep(for: wait)
        pictures.append(stage.picture())
    }

    private func scrollDown() {
        func scroll(_ view: UIView) -> UIScrollView? {
            if let view = view as? UIScrollView, !(view is UITextView) { return view }
            return view.subviews.lazy.compactMap(scroll).first
        }
        guard let list = sheet.flatMap({ scroll($0.view) }) else { return }
        let end = list.contentSize.height + list.adjustedContentInset.bottom - list.bounds.height
        list.contentOffset.y = max(-list.adjustedContentInset.top, end)
    }

    private func card(_ look: Look, member: MemberActions? = PeopleRecords.everything) -> UserCard {
        PeopleRecords.card(
            username: look.username, name: look.person,
            statusText: look.language == .ru ? "на встрече" : "in a meeting",
            roles: ["admin", "keeper"], roomRoles: ["moderator"], bio: look.words, offsetMin: 180, member: member,
            direct: "d", block: .block, canReport: true, blocking: .block)
    }

    private func closeSheet() async throws {
        stage.app.closePeople()
        try await nothing("closed")
    }

    private func begin(_ look: Look) async throws {
        stage = try await RoomStage(look.language, size: look.size, style: look.style)
        let rows = (0..<12).map { number in
            R.row(R.plain(look.words), author: R.author(look.person, username: look.username))
                .named("\(number)", atMs: R.at + Int64(number) * 60_000, followsPrevious: number % 3 != 0)
        }
        room = try await stage.open(Records.timeline(rows))
    }

    private func open(_ ask: PersonAsk = .author("u-bob")) async throws {
        acts.person(ask, "11")
        try await waitUntil("a sheet") { self.sheet.map { !$0.isBeingPresented } ?? false }
    }

    private func write(_ look: Look, _ name: String, columns: Int) throws {
        let folder = try XCTUnwrap(ProcessInfo.processInfo.environment["RUSTKET_ROW_PICTURES"])
        let (format, part) = (UIGraphicsImageRendererFormat(), pictures[0].size)
        format.scale = 1.4
        let lines = (pictures.count + columns - 1) / columns
        let size = CGSize(width: CGFloat(columns) * (part.width + 12), height: CGFloat(lines) * (part.height + 12))
        let sheet = UIGraphicsImageRenderer(size: size, format: format).image { context in
            UIColor.orange.setFill()
            context.fill(CGRect(origin: .zero, size: size))
            for (index, picture) in pictures.enumerated() {
                let (x, y) = (CGFloat(index % columns), CGFloat(index / columns))
                picture.draw(at: CGPoint(x: x * (part.width + 12), y: y * (part.height + 12)))
            }
        }
        try XCTUnwrap(sheet.pngData()).write(
            to: URL(fileURLWithPath: folder).appendingPathComponent("\(name)-\(look.name).png"))
        pictures = []
    }

    private func skipWithoutFolder() throws {
        let folder = ProcessInfo.processInfo.environment["RUSTKET_ROW_PICTURES"]
        try XCTSkipIf(folder?.isEmpty ?? true, "no folder for the pictures")
    }

    func testCards() async throws {
        try skipWithoutFolder()
        for look in looks {
            try await begin(look)
            // Everything, from its beginning and at its end.
            server.shows(card(look))
            try await open()
            try await shoot()
            scrollDown()
            try await shoot()
            try await closeSheet()
            // Little, and oneself.
            for shown in [
                PeopleRecords.card(username: look.username, name: ""),
                PeopleRecords.card(username: look.username, name: look.person, bio: look.words, isMe: true),
            ] {
                server.shows(shown)
                try await open()
                try await shoot()
                try await closeSheet()
            }
            // Being read, and the two failures.
            let gate = self.gate()
            server.onCard { _ in
                await gate.pass()
                throw FfiError.Timeout
            }
            try await open()
            try await shoot()
            gate.open()
            try await shoot()
            try await closeSheet()
            server.onCard { _ in throw FfiError.Refused(refusal: .unknownUser) }
            try await open()
            try await shoot()
            try await closeSheet()
            try write(look, "card", columns: 4)
            try await stage.close()
            stage = nil
        }
    }

    func testDeeds() async throws {
        try skipWithoutFolder()
        for look in looks {
            try await begin(look)
            server.shows(card(look))
            try await open()
            let model = try XCTUnwrap(people.card)
            try await waitUntil("read") { model.takesTap }
            // Under way, done, failed, half done.
            let gate = self.gate()
            ofRoom.onMember { _ in await gate.pass() }
            model.choose(.ignore)
            scrollDown()
            try await shoot()
            server.shows(card(look, member: PeopleRecords.member(mute: .mute, remove: true, ignore: .unignore)))
            gate.open()
            try await shoot(.seconds(2))
            ofRoom.onMember { _ in throw FfiError.NotConnected }
            model.choose(.unignore)
            try await shoot(.seconds(2))
            server.shows(
                PeopleRecords.card(
                    username: look.username, name: look.person, member: PeopleRecords.member(ignore: .ignore),
                    canReport: true, blocking: .block, ignores: true))
            try await closeSheet()
            try await open()
            let other = try XCTUnwrap(people.card)
            try await waitUntil("read") { other.takesTap }
            server.onBlock { _ in
                BlockOutcome(ignore: .ignored, failed: ErrorInfo(kind: .notConnected, reason: nil))
            }
            other.choose(.block)
            other.answer(try XCTUnwrap(other.question).number, yes: true)
            try await shoot(.seconds(2))
            // The questions.
            try await closeSheet()
            server.shows(card(look))
            try await open()
            let last = try XCTUnwrap(people.card)
            for action in [MemberAction.mute, .remove, .block] {
                let model = last
                try await waitUntil("it takes a tap") { model.takesTap }
                model.choose(action)
                try await waitUntil("asked") { self.alert != nil }
                try await shoot(.seconds(1.6))
                model.answer(try XCTUnwrap(model.question).number, yes: false)
                try await waitUntil("answered") { self.alert == nil }
            }
            try await closeSheet()
            try write(look, "deed", columns: 4)
            try await stage.close()
            stage = nil
        }
    }

    func testReports() async throws {
        try skipWithoutFolder()
        for look in looks {
            try await begin(look)
            try await open(.reportUser)
            try await shoot()
            let field = try field()
            let long = String(repeating: look.words + " ", count: 1 + Int(reportMaxChars()) / look.words.count)
            field.insertText(String(long.prefix(Int(reportMaxChars()) - 12)))
            try await Task.sleep(for: .milliseconds(300))
            scrollDown()
            try await shoot()
            field.selectAll(nil)
            field.insertText(look.words)
            let gate = self.gate()
            ofRoom.onReport {
                await gate.pass()
                throw FfiError.NotConnected
            }
            let model = try XCTUnwrap(people.report)
            model.send()
            try await shoot()
            gate.open()
            try await shoot(.seconds(2))
            ofRoom.onReport { throw FfiError.Timeout }
            model.send()
            try await shoot(.seconds(2))
            try await closeSheet()
            try await open(.report)
            try await shoot()
            try await closeSheet()
            try write(look, "report", columns: 3)
            try await stage.close()
            stage = nil
        }
    }

    func testTurned() async throws {
        try skipWithoutFolder()
        for look in looks {
            try await begin(look)
            try await stage.turn(.landscapeRight)
            server.shows(card(look))
            try await open()
            try await shoot()
            scrollDown()
            try await shoot()
            let model = try XCTUnwrap(people.card)
            for action in [MemberAction.remove, .block] {
                try await waitUntil("it takes a tap") { model.takesTap }
                model.choose(action)
                try await waitUntil("asked") { self.alert != nil }
                try await shoot(.seconds(1.6))
                model.answer(try XCTUnwrap(model.question).number, yes: false)
                try await waitUntil("answered") { self.alert == nil }
            }
            ofRoom.onMember { _ in throw FfiError.NotConnected }
            model.choose(.ignore)
            try await shoot(.seconds(2))
            try await closeSheet()
            try await open(.reportUser)
            try await shoot()
            try await closeSheet()
            try write(look, "turned", columns: 2)
            try await stage.close()
            stage = nil
        }
    }
}
