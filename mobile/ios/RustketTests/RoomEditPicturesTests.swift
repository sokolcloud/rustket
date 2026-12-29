import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// Pictures of the edit of a message, for a person to look at: written into the folder that `RUSTKET_ROW_PICTURES`
/// names, and skipped without it. The keyboard is a window of its own: its place is empty here.
@MainActor
final class RoomEditPicturesTests: XCTestCase {
    private struct Look {
        let name: String
        let language: TextLanguage
        let person, words: String
        let style: UIUserInterfaceStyle
        let size: UIContentSizeCategory
    }

    private let looks: [Look] = {
        let english = "The build is green again, and the notes are in the usual place."
        let russian = "Сборка снова зелёная, а заметки лежат там же, где и всегда."
        let largest = UIContentSizeCategory.accessibilityExtraExtraExtraLarge
        return [
            Look(
                name: "light-en", language: .en, person: "Maya Lindqvist", words: english, style: .light, size: .large),
            Look(
                name: "dark-ru", language: .ru, person: "Екатерина Воробьёва", words: russian, style: .dark,
                size: .large),
            Look(
                name: "largest-light-ru", language: .ru, person: "Екатерина Воробьёва", words: russian, style: .light,
                size: largest),
            Look(
                name: "largest-dark-en", language: .en, person: "Maya Lindqvist", words: english, style: .dark,
                size: largest),
        ]
    }()

    private var stage: RoomStage!

    override func tearDown() async throws {
        try await stage?.close()
        stage = nil
    }

    func testEdit() async throws {
        guard let folder = ProcessInfo.processInfo.environment["RUSTKET_ROW_PICTURES"], !folder.isEmpty else {
            throw XCTSkip("no folder for the pictures")
        }
        for look in looks {
            let (upright, turned) = try await pictures(look)
            for (name, pictures) in [("edit", upright), ("edit-turned", turned)] {
                try XCTUnwrap(sheet(pictures, columns: name == "edit" ? 4 : 2).pngData()).write(
                    to: URL(fileURLWithPath: folder).appendingPathComponent("\(name)-\(look.name).png"))
            }
        }
    }

    private func sheet(_ pictures: [UIImage], columns: Int) -> UIImage {
        let (format, part) = (UIGraphicsImageRendererFormat(), pictures[0].size)
        format.scale = 1.4
        let lines = (pictures.count + columns - 1) / columns
        let size = CGSize(
            width: CGFloat(columns) * (part.width + 12), height: CGFloat(lines) * (part.height + 12))
        return UIGraphicsImageRenderer(size: size, format: format).image { context in
            UIColor.orange.setFill()
            context.fill(CGRect(origin: .zero, size: size))
            for (index, picture) in pictures.enumerated() {
                picture.draw(
                    at: CGPoint(
                        x: CGFloat(index % columns) * (part.width + 12),
                        y: CGFloat(index / columns) * (part.height + 12)))
            }
        }
    }

    private func pictures(_ look: Look) async throws -> (upright: [UIImage], turned: [UIImage]) {
        stage = try await RoomStage(look.language, size: look.size, style: look.style)
        func shoot() async throws -> UIImage {
            try await Task.sleep(for: .seconds(1.2))
            return stage.picture()
        }
        let rows = (0..<12).map { number in
            RowRecords.row(RowRecords.plain(look.words), author: RowRecords.author(look.person))
                .named("\(number)", atMs: RowRecords.at + Int64(number) * 60_000, followsPrevious: number % 3 != 0)
        }
        let room = try await stage.open()
        try room.publish(Records.timeline(rows))
        try await waitUntil("the rows") { self.stage.model?.newest?.rows.count == 12 }
        let (model, words) = (try XCTUnwrap(stage.model), look.words)
        let long = Array(repeating: words, count: 4).joined(separator: " ")
        room.edits.onSource { $0 == "10" ? long : words }
        let page = try XCTUnwrap(stage.page)
        func isEdited(_ id: String) async throws {
            try await waitUntil("the edit") { page.composer.value.edit?.id == "m:\(id)" }
        }
        var (upright, turned): ([UIImage], [UIImage]) = ([], [])

        // The bar alone, with the keyboard.
        model.edit("11")
        try await isEdited("11")
        upright.append(try await shoot())
        page.leaveField()
        page.field.closeKeyboard()
        upright.append(try await shoot())
        try await stage.turn(.landscapeRight)
        turned.append(try await shoot())
        try await stage.turn(.portrait)

        // A save on its way.
        let gate = room.edits.hold(FfiError.Refused(refusal: .changedMeanwhile))
        defer { gate.open() }
        page.field.insertText(" .")
        try await waitUntil("on") { page.sendButton.isEnabled }
        page.sendButton.sendActions(for: .primaryActionTriggered)
        upright.append(try await shoot())
        gate.open()

        // A note over the bar, and the question.
        try await waitUntil("the note") { page.composer.value.line != nil }
        upright.append(try await shoot())
        try await stage.turn(.landscapeRight)
        turned.append(try await shoot())
        try await stage.turn(.portrait)
        model.endEdit()
        upright.append(try await shoot())
        model.answer(try XCTUnwrap(model.writing.edit.question).id, yes: true)
        try await waitUntil("the end") { !model.writing.edit.isOpen }

        // A long message.
        model.edit("10")
        try await isEdited("10")
        page.leaveField()
        page.field.closeKeyboard()
        upright.append(try await shoot())
        try await stage.turn(.landscapeRight)
        turned.append(try await shoot())
        try await stage.turn(.portrait)

        try await stage.close()
        stage = nil
        return (upright, turned)
    }
}
