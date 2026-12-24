import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The server's avatars in the list. No message names a room.
@MainActor
final class RoomPicturesTests: XCTestCase {
    /// A server that answers when the test says so.
    @MainActor
    private final class Server {
        private var waiting: [String: [CheckedContinuation<Asset, any Error>]] = [:]
        private var answers: [String: Asset] = [:]
        /// Of what it has not been given.
        var isEmpty = false
        private(set) var asked: [String] = []

        func fetch(_ address: String) async throws -> Asset {
            asked.append(address)
            if let answer = answers[address] { return answer }
            if isEmpty { throw FfiError.Internal(reason: "none") }
            return try await withCheckedThrowingContinuation { waiting[address, default: []].append($0) }
        }

        func give(_ address: String, _ asset: Asset) {
            answers[address] = asset
            for call in waiting.removeValue(forKey: address) ?? [] { call.resume(returning: asset) }
        }

        func stop() {
            for call in waiting.values.joined() { call.resume(throwing: FfiError.AccountStopped) }
            waiting = [:]
        }
    }

    private struct Weak {
        weak var list: UICollectionView?
    }

    private struct Screen: View {
        let items: [RoomItem]
        let rooms: RoomListModel
        let texts: Texts
        let avatars: AvatarSource

        var body: some View {
            RoomCollection(
                head: [], items: items,
                drawing: RowDrawing(
                    now: Date(timeIntervalSince1970: 1_000_000), formats: RoomFormats(.en), presence: true),
                covered: 0, texts: texts, avatars: avatars, rooms: rooms, retry: {}, act: { _ in }
            )
            .ignoresSafeArea()
        }
    }

    private let server = Server()
    private var loader: AvatarLoader!
    private var window: UIWindow!

    override func setUp() async throws {
        loader = Pictures.loader()
        loader.connect { [server] _, address in try await server.fetch(address) }
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = UIWindow(windowScene: try XCTUnwrap(scene))
        window.overrideUserInterfaceStyle = .light
        window.isHidden = false
    }

    override func tearDown() async throws {
        window?.rootViewController = nil
        window?.isHidden = true
        window = nil
        server.stop()
        loader?.close()
        loader = nil
    }

    private var avatars: AvatarSource { AvatarSource(loader: loader, server: "a") }

    /// No ground of our own letters has this green.
    private static func color(_ number: Int) -> UIColor {
        UIColor(red: CGFloat(number * 4) / 255, green: 200 / 255, blue: 1, alpha: 1)
    }

    private func picture(_ number: Int) throws -> Asset {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.preferredRange = .standard
        let image = UIGraphicsImageRenderer(size: CGSize(width: 200, height: 200), format: format).image {
            Self.color(number).setFill()
            $0.fill(CGRect(x: 0, y: 0, width: 200, height: 200))
        }
        return Asset(bytes: try XCTUnwrap(image.pngData()), contentType: "image/png", letter: nil)
    }

    private func item(_ number: Int) -> RoomItem {
        let row = RoomRow(
            rid: "\(number)", kind: .direct, name: "Room", roomName: "", avatarUrl: "/avatar/\(number)",
            indicator: Indicator(count: 0, variant: nil, dot: false, highlighted: false, marked: false),
            favorite: false, muted: false, readOnly: false, encrypted: false, invited: false, hasDraft: false,
            dmStatus: .online, lastActivityMs: 1000, preview: nil)
        return .room(row, key: "r:\(number)")
    }

    private func open(_ numbers: Range<Int>) async throws -> UICollectionView {
        let screen = Screen(
            items: numbers.map(item), rooms: .alone(),
            texts: Texts(directory: KitFiles.strings, language: .en) { _ in }, avatars: avatars)
        window.rootViewController = UIHostingController(rootView: screen)
        func find(_ view: UIView) -> UICollectionView? {
            view as? UICollectionView ?? view.subviews.lazy.compactMap(find).first
        }
        var list: UICollectionView?
        try await waitUntil("the lines") {
            list = self.window.flatMap(find)
            return list?.visibleCells.isEmpty == false
        }
        return try XCTUnwrap(list)
    }

    /// Of the window as it is on screen, a pixel for a point.
    private func shown() throws -> CGImage {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.preferredRange = .standard
        let image = UIGraphicsImageRenderer(bounds: window.bounds, format: format).image { _ in
            window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
        }
        return try XCTUnwrap(image.cgImage)
    }

    /// Whose picture each row that is wholly seen shows; nil: a letter.
    private func pictures(_ list: UICollectionView, _ image: CGImage) throws -> [Int: Int?] {
        var found: [Int: Int?] = [:]
        for path in list.indexPathsForVisibleItems {
            guard let frame = list.layoutAttributesForItem(at: path)?.frame else { continue }
            let place = list.convert(frame, to: nil)
            guard window.bounds.contains(place) else { continue }
            // Beside the letter in the middle.
            let pixel = try Pixel(image, x: 24, y: Int(place.midY) - 14)
            let isPicture = abs(Int(pixel.green) - 200) < 4
            found.updateValue(isPicture ? Int((Double(pixel.red) / 4).rounded()) : nil, forKey: path.item)
        }
        return found
    }

    func testAPictureThatComesChangesItsRowAlone() async throws {
        let list = try await open(0..<8)
        try await waitUntil("the first downloads") { self.server.asked.count == 4 }
        let before = try shown()
        XCTAssertTrue(try pictures(list, before).values.allSatisfy { $0 == nil })
        let cells = list.visibleCells
        server.give("/avatar/2", try picture(2))
        try await waitUntil("the picture") {
            guard let image = try? self.shown() else { return false }
            return (try? self.pictures(list, image))?[2] == .some(2)
        }
        let after = try shown()
        XCTAssertEqual(try pictures(list, after).filter { $0.value != nil }.count, 1)
        XCTAssertEqual(list.visibleCells, cells)
        for path in list.indexPathsForVisibleItems {
            let frame = try XCTUnwrap(list.layoutAttributesForItem(at: path)?.frame)
            let place = list.convert(frame, to: nil).integral.insetBy(dx: 0, dy: 1)
            let (old, new) = (Self.bytes(of: before, in: place), Self.bytes(of: after, in: place))
            XCTAssertNotNil(old)
            XCTAssertEqual(old == new, path.item != 2, "row \(path.item)")
        }
    }

    private static func bytes(of image: CGImage, in place: CGRect) -> Data? {
        image.cropping(to: place).flatMap { UIImage(cgImage: $0).pngData() }
    }

    /// How often the views around the avatars are drawn.
    @MainActor
    private final class Drawn {
        private(set) var rows: [Int: Int] = [:]

        func count(_ number: Int) { rows[number, default: 0] += 1 }
    }

    private struct CountedRow: View {
        let number: Int
        let drawn: Drawn

        var body: some View {
            let _ = drawn.count(number)
            HStack {
                Avatar(name: "Room", kind: .direct, address: "/avatar/\(number)")
                Text(verbatim: "Room")
            }
        }
    }

    func testNoRowIsDrawnAgainForAPicture() async throws {
        let drawn = Drawn()
        window.rootViewController = UIHostingController(
            rootView: VStack { ForEach(0..<4, id: \.self) { CountedRow(number: $0, drawn: drawn) } }
                .environment(\.avatars, avatars))
        try await waitUntil("the downloads") { self.server.asked.count == 4 }
        _ = try shown()
        let before = drawn.rows
        XCTAssertEqual(before.count, 4)
        let changes = loader.changes
        server.give("/avatar/1", try picture(1))
        try await waitUntil("the picture") { self.loader.changes > changes }
        _ = try shown()
        XCTAssertEqual(drawn.rows, before)
    }

    /// The cells come back for other rooms, those with odd numbers without a picture.
    func testACellNeverShowsThePictureOfAnotherRoom() async throws {
        for number in stride(from: 0, to: 60, by: 2) { server.give("/avatar/\(number)", try picture(number)) }
        server.isEmpty = true
        let list = try await open(0..<60)
        var seen = Set<Int>()
        for round in 0..<3 {
            for item in [0, 25, 7, 48, 13, 33, 59, 20, 41] {
                list.scrollToItem(at: IndexPath(item: item, section: 0), at: .centeredVertically, animated: false)
                // The first picture after the jump, and one a little later.
                for _ in 0..<2 {
                    for (row, picture) in try pictures(list, try shown()) {
                        guard let picture else { continue }
                        XCTAssertEqual(picture, row, "round \(round)")
                        seen.insert(row)
                    }
                    try await Task.sleep(for: .milliseconds(30))
                }
            }
        }
        XCTAssertGreaterThan(seen.count, 10)
    }

    /// Nothing is fetched any more for rows that are gone.
    func testAListThatGoesAsksForNothing() async throws {
        let gone = Weak(list: try await open(0..<8))
        try await waitUntil("the first downloads") { self.server.asked.count == 4 }
        window.rootViewController = UIViewController()
        try await waitUntil("the list is gone") { gone.list == nil }
        for address in server.asked { server.give(address, try picture(1)) }
        // The next ones would begin with these.
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(server.asked.count, 4)
    }

    @Observable final class Way {
        var path: [Int] = []
        var isAway = false
    }

    private struct Pages: View {
        @Bindable var way: Way

        var body: some View {
            NavigationStack(path: $way.path) {
                VStack {
                    ForEach(0..<6, id: \.self) { Avatar(name: "Room", kind: .direct, address: "/avatar/\($0)") }
                }
                .onDisappear { way.isAway = true }
                .navigationDestination(for: Int.self) { _ in Text(verbatim: "Page") }
            }
        }
    }

    /// It lives on under the page, and wants its pictures again when it is back.
    func testAvatarsUnderAPageAskForNothing() async throws {
        let way = Way()
        window.rootViewController = UIHostingController(rootView: Pages(way: way).environment(\.avatars, avatars))
        try await waitUntil("the first downloads") { self.server.asked.count == 4 }
        way.path = [1]
        try await waitUntil("the page") { way.isAway }
        // The next ones would begin when these end. (A picture that comes would draw the avatars again.)
        server.stop()
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(server.asked.count, 4)
        way.path = []
        try await waitUntil("the others") { self.server.asked.count == 6 }
    }

    /// The list jumps on before it has shown them, and goes.
    func testCellsThatWereNeverOnScreenAskForNothing() async throws {
        var list: UICollectionView? = try await open(0..<60)
        let gone = Weak(list: list)
        try await waitUntil("the first downloads") { self.server.asked.count == 4 }
        autoreleasepool {
            for item in [30, 50, 15, 45] {
                list?.scrollToItem(at: IndexPath(item: item, section: 0), at: .top, animated: false)
                list?.layoutIfNeeded()
            }
            window.rootViewController = UIViewController()
            list = nil
        }
        try await waitUntil("the list is gone") { gone.list == nil }
        // The next ones would begin when these end.
        server.stop()
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(server.asked.count, 4)
    }

    func testTheServersLettersAreDrawnInItsColours() async throws {
        let list = try await open(0..<2)
        try await waitUntil("the downloads") { self.server.asked.count == 2 }
        // The green of the pictures.
        let letter = LetterAvatar(background: 0xFF0C_C8FF, foreground: 0xFFFF_FFFF, text: "R")
        server.give("/avatar/0", Asset(bytes: Data("<svg/>".utf8), contentType: "image/svg+xml", letter: letter))
        try await waitUntil("the letter") {
            guard let image = try? self.shown() else { return false }
            return (try? self.pictures(list, image))?[0] == .some(3)
        }
    }
}
