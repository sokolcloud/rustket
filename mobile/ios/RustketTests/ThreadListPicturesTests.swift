import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// Pictures of the list of a room's threads and of the button that leads there, as `RoomThreadPicturesTests` makes
/// them.
@MainActor
final class ThreadListPicturesTests: XCTestCase {
    private struct Look {
        let name: String
        let language: TextLanguage
        let person, words: String
        let style: UIUserInterfaceStyle
        let size: UIContentSizeCategory
    }

    private let looks: [Look] = {
        let english = ("Maya Lindqvist", "The build is green again, and the notes are in the usual place, by the door.")
        let russian = ("Екатерина Воробьёва", "Сборка снова зелёная, а заметки лежат там же, где и всегда, у двери.")
        let largest = UIContentSizeCategory.accessibilityExtraExtraExtraLarge
        func look(
            _ name: String, _ language: TextLanguage, _ style: UIUserInterfaceStyle, _ size: UIContentSizeCategory
        ) -> Look {
            let (person, words) = language == .ru ? russian : english
            return Look(name: name, language: language, person: person, words: words, style: style, size: size)
        }
        return [
            look("light-en", .en, .light, .large), look("dark-ru", .ru, .dark, .large),
            look("largest-light-ru", .ru, .light, largest), look("largest-dark-en", .en, .dark, largest),
        ]
    }()

    private var stage: RoomStage!

    override func tearDown() async throws {
        try await stage?.close()
        stage = nil
    }

    func testThreadList() async throws {
        guard let folder = ProcessInfo.processInfo.environment["RUSTKET_ROW_PICTURES"], !folder.isEmpty else {
            throw XCTSkip("no folder for the pictures")
        }
        for look in looks {
            let (upright, turned) = try await pictures(look)
            for (name, pictures) in [("threads", upright), ("threads-turned", turned)] {
                try XCTUnwrap(sheet(pictures, columns: name == "threads" ? 5 : 2).pngData()).write(
                    to: URL(fileURLWithPath: folder).appendingPathComponent("\(name)-\(look.name).png"))
            }
        }
    }

    func testButton() async throws {
        guard let folder = ProcessInfo.processInfo.environment["RUSTKET_ROW_PICTURES"], !folder.isEmpty else {
            throw XCTSkip("no folder for the pictures")
        }
        func mark(_ count: UInt64, _ variant: BadgeVariant, dot: Bool = false) -> Indicator {
            Indicator(count: count, variant: variant, dot: dot, highlighted: true, marked: true)
        }
        let marks: [(Indicator?, [String])] = [
            (nil, []), (mark(3, .thread), ["p"]), (mark(1234, .unread), ["p"]), (mark(0, .thread, dot: true), ["p"]),
        ]
        for look in looks {
            var pictures: [UIImage] = []
            stage = try await RoomStage(look.language, size: look.size, style: look.style)
            let row = Records.message(
                "p", at: RowRecords.at, body: RowRecords.plain(look.words), thread: Records.summary(2))
            let room = try await stage.open(Records.timeline([row], version: 3))
            var version: UInt64 = 10
            for draft in [false, true] {
                if draft {
                    stage.app.openThread(of: "p", in: try XCTUnwrap(stage.model))
                    try await waitUntil("the thread") {
                        self.stage.model?.chat.thread == "p" && self.stage.model?.phase == .open
                    }
                    let composer = try XCTUnwrap(stage.model?.writing.composer)
                    composer.typed(look.words, base: composer.version)
                    try await Task.sleep(for: .seconds(1))
                    try XCTUnwrap(pages).popViewController(animated: false)
                    try await waitUntil("the room") { self.stage.model?.chat.thread == nil }
                    try await Task.sleep(for: .seconds(1))
                }
                for name in ["Lounge", look.words] {
                    for (mark, ids) in marks {
                        version += 1
                        let header = Records.header(name, unreadThreads: ids, mark: mark)
                        try room.publish(Records.timeline([row], version: version).with(header: header))
                        try await Task.sleep(for: .seconds(0.7))
                        let whole = stage.picture()
                        let part = CGSize(width: whole.size.width, height: 130)
                        pictures.append(
                            UIGraphicsImageRenderer(size: part).image { _ in whole.draw(at: .zero) })
                    }
                }
            }
            try await stage.close()
            stage = nil
            try XCTUnwrap(sheet(pictures, columns: 4).pngData()).write(
                to: URL(fileURLWithPath: folder).appendingPathComponent("threads-button-\(look.name).png"))
        }
    }

    private var pages: UINavigationController? {
        func stack(_ from: UIViewController) -> UINavigationController? {
            from as? UINavigationController ?? from.children.lazy.compactMap(stack).first
        }
        return stage.window.rootViewController.flatMap(stack)
    }

    private var list: UICollectionView? {
        func find(_ view: UIView) -> UICollectionView? {
            if view.accessibilityIdentifier == "threads.list" { return view as? UICollectionView }
            return view.subviews.lazy.compactMap(find).first
        }
        return find(stage.window)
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
        var (upright, turned): ([UIImage], [UIImage]) = ([], [])
        /// `at`: how far down the list, 0 to 1; nil: where it stands.
        func shoot(at place: CGFloat? = nil, isTurned: Bool = false) async throws {
            if isTurned { try await stage.turn(.landscapeRight) }
            try await Task.sleep(for: .seconds(1))
            if let place, let list {
                let top = -list.adjustedContentInset.top
                let end = max(top, list.contentSize.height + list.adjustedContentInset.bottom - list.bounds.height)
                list.contentOffset.y = top + (end - top) * place
                try await Task.sleep(for: .seconds(0.5))
            }
            if isTurned { turned.append(stage.picture()) } else { upright.append(stage.picture()) }
            if isTurned { try await stage.turn(.portrait) }
        }
        let isLarge = look.size != .large
        let hour: Int64 = 3_600_000
        func row(
            _ id: String, preview: String? = nil, replies: UInt64 = 12, followers: Int = 0, count: UInt64? = nil,
            following: FollowState = .notFollowing, unread: ThreadMark? = nil, unsent: UnsentMark? = nil
        ) -> ThreadListRow {
            Records.threadRow(
                id, at: RowRecords.at, name: look.person, preview: preview ?? look.words, replies: replies,
                lastReply: replies == 0 ? nil : RowRecords.at + hour, followers: followers, count: count,
                following: following, unread: unread, unsent: unsent)
        }
        let dot = ThreadMark(variant: .thread, filled: false)
        let every = [
            row("a", followers: 3, following: .following, unread: dot),
            row("b", preview: "OK", replies: 1, followers: 5, count: 1240),
            row("c", count: 7, following: .unknown), row("d", unsent: .failed),
            row("e", following: .following, unsent: .waiting), row("f", replies: 0),
            row("g", followers: 2, following: .following, unread: ThreadMark(variant: .mention, filled: true)),
        ]
        let parent = Records.message(
            "w", at: RowRecords.at, body: RowRecords.plain(look.words), thread: Records.summary(2))
        let room = try await stage.open(Records.timeline([parent], version: 3))
        // A text waits in a thread that the list does not know.
        stage.app.openThread(of: "w", in: try XCTUnwrap(stage.model))
        try await waitUntil("the thread") { self.stage.model?.chat.thread == "w" && self.stage.model?.phase == .open }
        let composer = try XCTUnwrap(stage.model?.writing.composer)
        composer.typed(look.words, base: composer.version)
        try await Task.sleep(for: .seconds(1))
        try XCTUnwrap(pages).popViewController(animated: false)
        try await waitUntil("the room") { self.stage.model?.chat.thread == nil }

        // The first list: its ring, its failure, then without a thread.
        let gate = Gate()
        defer { gate.open() }
        room.onThreadList { _ in
            await gate.pass()
            throw FfiError.Network(reason: "")
        }
        stage.app.openThreads(of: try XCTUnwrap(stage.model))
        try await shoot()
        gate.open()
        try await shoot()
        room.onThreadList(nil)
        func model() throws -> ThreadListModel { try XCTUnwrap(stage.app.threads(of: RoomStage.rid)) }
        func opened(_ number: Int) async throws -> FakeThreadList {
            try await waitUntil("a list") { room.threadLists.count >= number }
            return room.threadLists[number - 1]
        }
        var number = room.threadLists.count
        try model().retry()
        number += 1
        var threads = try await opened(number)
        composer.typed("", base: composer.version)
        try threads.publish(threads.next([]))
        try await shoot(at: 0)
        composer.typed(look.words, base: composer.version)

        // Rows of every kind.
        try threads.publish(threads.next(every))
        for place in isLarge ? [0, 0.15, 0.3, 0.45, 0.6, 0.75, 0.9, 1] : [0, 1] { try await shoot(at: place) }
        try await shoot(at: 0, isTurned: true)
        try await shoot(at: isLarge ? 0.2 : 0.6, isTurned: true)

        // The bell's change is on its way, offline.
        let bells = Gate()
        defer { bells.open() }
        threads.onFollow { _ in await bells.pass() }
        try model().ring(.unfollow, of: "a")
        try stage.connect(.offline)
        try await shoot(at: 0)
        try stage.connect(.online)
        bells.open()

        // A page that fails.
        threads.onMore { throw FfiError.Network(reason: "") }
        try threads.publish(threads.next(every, more: true))
        try await shoot(at: 1)
        try await shoot(at: 1)
        try await shoot(at: 1, isTurned: true)

        // Searched, with the keyboard.
        try model().choose(.following)
        try model().type(String(look.words.prefix(9)))
        try await waitUntil("the search") { room.threadLists.last?.words.isEmpty == false }
        threads = try XCTUnwrap(room.threadLists.last)
        try threads.publish(threads.next([every[0], every[6]]))
        try await shoot(at: 0)
        if let field = field() { field.becomeFirstResponder() }
        try await shoot(at: 0)
        try await shoot(at: 0, isTurned: true)
        stage.window.endEditing(true)

        // Nobody searches here.
        try room.publish(
            Records.timeline([parent], version: 20).with(header: Records.header(encrypted: true, search: .encrypted)))
        try await waitUntil("another list") { room.threadLists.last?.words.isEmpty == true }
        threads = try XCTUnwrap(room.threadLists.last)
        try threads.publish(threads.next(every))
        try await shoot(at: 0)

        try await stage.close()
        stage = nil
        return (upright, turned)
    }

    private func field() -> UITextField? {
        func find(_ view: UIView) -> UITextField? {
            view as? UITextField ?? view.subviews.lazy.compactMap(find).first
        }
        return find(stage.window)
    }
}
