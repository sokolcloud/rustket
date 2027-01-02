import RustketCore
import XCTest

@testable import RustketKit

/// What the app model tells the pictures of its accounts.
@MainActor
final class AppPicturesTests: XCTestCase {
    private let clock = ManualClock()
    private let (a, b) = (FakeAccount("a"), FakeAccount("b"))
    private var core: FakeCore!
    private var app: AppModel!
    private var pictures: PictureLoader<String>!
    private var ofMessages: PictureLoader<String>!
    private var emoji: PictureLoader<String>!
    private var revision: UInt64 = 10
    private let viewer = UUID()

    override func setUp() async throws {
        for account in [a, b] {
            account.set(Records.state(2, id: account.id, phase: .signedIn, connection: .online, user: "alice"))
            account.onAsset { Records.asset($0) }
        }
        core = FakeCore([a, b])
        pictures = PictureLoader(clock: clock.model) { asset, _ in String(decoding: asset.bytes, as: UTF8.self) }
        ofMessages = PictureLoader(
            clock: clock.model,
            .messages(size: \.utf8.count) { asset, _ in String(decoding: asset.bytes, as: UTF8.self) })
        emoji = PictureLoader(
            clock: clock.model,
            .emoji(size: \.utf8.count) { asset, _ in String(decoding: asset.bytes, as: UTF8.self) })
        app = AppModel(
            core: core, pictures: pictures, messagePictures: ofMessages, emojiPictures: emoji, clock: clock.model,
            log: { _ in })
        app.launch()
        app.scene(.active)
        try await waitUntil("started") { app.screen == .home(id: "a") }
    }

    override func tearDown() async throws {
        try await closeInTime(app)
        app = nil
        pictures = nil
        ofMessages = nil
        emoji = nil
    }

    private func ask(_ address: String, of id: String = "a", for viewer: UUID? = nil) -> String? {
        switch pictures.ask(server: id, address: address, pixels: 10, for: viewer ?? self.viewer) {
        case .picture(let text)?: return text
        case .letter?, nil: return nil
        }
    }

    private func shows(_ address: String, of id: String = "a", for viewer: UUID? = nil) async throws {
        try await waitUntil("the picture") { ask(address, of: id, for: viewer) == address }
    }

    private func publish(
        _ account: FakeAccount, _ phase: AccountPhase, _ connection: Connection = .online, user: String? = nil
    ) async throws {
        revision += 1
        let next = revision
        account.set(Records.state(next, id: account.id, phase: phase, connection: connection, user: user))
        try account.observer?.onState(state: account.state())
        try await waitUntil("the state") { app.accounts.first { $0.id == account.id }?.state.revision == next }
    }

    func testEachAccountFetchesItsOwn() async throws {
        let other = UUID()
        try await shows("/avatar/x")
        try await shows("/avatar/y", of: "b", for: other)
        XCTAssertEqual(a.assets, ["/avatar/x"])
        XCTAssertEqual(b.assets, ["/avatar/y"])
        XCTAssertNil(ask("/avatar/x", of: "nobody", for: UUID()))
    }

    func testALateAnswerAfterASignOutIsNotKept() async throws {
        let gate = Gate()
        a.onAsset {
            await gate.pass()
            return Records.asset($0)
        }
        XCTAssertNil(ask("/avatar/x"))
        try await waitUntil("under way") { a.assets.count == 1 }
        a.onAsset { _ in throw FfiError.NotSignedIn }
        try await publish(a, .signedOut(reason: .forceLogout))
        gate.open()
        try await quietWindow(0.05)
        XCTAssertNil(ask("/avatar/x"))
        XCTAssertEqual(pictures.bytes, 0)
        // Signed in again: asked for at once.
        a.onAsset { Records.asset($0) }
        try await publish(a, .signedIn, .connecting, user: "alice")
        try await shows("/avatar/x")
    }

    func testAnotherUserGetsNothingOfTheLast() async throws {
        try await shows("/avatar/x")
        a.onAsset { _ in throw FfiError.Timeout }
        try await publish(a, .signedIn, user: "bob")
        XCTAssertNil(ask("/avatar/x"))
        XCTAssertEqual(pictures.bytes, 0)
    }

    func testASuspensionKeepsThePictures() async throws {
        try await shows("/avatar/x")
        try await publish(a, .suspended, .offline, user: "alice")
        XCTAssertEqual(ask("/avatar/x"), "/avatar/x")
        XCTAssertEqual(pictures.bytes, 400)
        app.scene(.background)
        XCTAssertEqual(pictures.bytes, 0)
        XCTAssertNil(ask("/avatar/y", for: UUID()))
        try await quietWindow(0.05)
        XCTAssertEqual(a.assets, ["/avatar/x"])
        app.scene(.active)
        try await waitUntil("asked") { a.assets == ["/avatar/x", "/avatar/y"] }
    }

    func testComingOnlineAsksAgainForWhatFailed() async throws {
        try await publish(a, .signedIn, .connecting, user: "alice")
        a.onAsset { _ in throw FfiError.Network(reason: "down") }
        XCTAssertNil(ask("/avatar/x"))
        try await waitUntil("the pause") { clock.waits.contains(.seconds(15)) }
        a.onAsset { Records.asset($0) }
        // Another state of the same connection is no return.
        try await publish(a, .signedIn, .connecting, user: "alice")
        try await publish(b, .signedIn, .online, user: "alice")
        try await quietWindow(0.05)
        XCTAssertEqual(a.assets.count, 1)
        try await publish(a, .signedIn, .online, user: "alice")
        try await shows("/avatar/x")
    }

    func testAChangedAvatarIsFetchedAgain() async throws {
        let (user, room, other) = (UUID(), UUID(), UUID())
        try await shows("https://a.example.com/avatar/leo", for: user)
        try await shows("https://a.example.com/avatar/room/D", for: room)
        try await shows("https://a.example.com/avatar/leo", of: "b", for: other)
        try a.notify(.avatarChanged(username: "leo", userId: nil, rid: nil, discussions: []))
        try await waitUntil("the user's") { a.assets.count == 3 }
        try a.notify(.avatarChanged(username: nil, userId: nil, rid: "R", discussions: ["D"]))
        try await waitUntil("the discussion's") { a.assets.count == 4 }
        XCTAssertEqual(b.assets.count, 1)
        XCTAssertNil(app.messages.current)
    }

    func testARemovalForgetsThePicturesOfTheWorkspace() async throws {
        let other = UUID()
        try await shows("/avatar/x")
        try await shows("/avatar/x", of: "b", for: other)
        app.leave.ask(.remove, serverId: "a")
        try await waitUntil("the question") { app.leave.ask?.step == .confirm }
        app.leave.confirmed()
        try await waitUntil("removed") { app.accounts.count == 1 }
        XCTAssertNil(ask("/avatar/x"))
        XCTAssertEqual(ask("/avatar/x", of: "b", for: other), "/avatar/x")
        XCTAssertEqual(pictures.bytes, 400)
        XCTAssertEqual(a.assets.count, 1)
    }

    /// Both loaders hear the same, but for a changed avatar.
    func testThePicturesOfMessagesAreToldTheSame() async throws {
        let row = RowPictures<String>()
        let place = PicturePlace(width: 100, height: 100)
        func shown(_ address: String) -> PictureShown {
            let look = PictureLook(number: 0, address: address, original: "", type: nil, place: place)!
            return row.shown([look], from: ofMessages, server: "a", scale: 1)[0]
        }
        let avatar = "https://a.example.com/avatar/leo"
        try await waitUntil("the picture") { shown(avatar) == .bitmap }
        XCTAssertEqual(ofMessages.bytes, avatar.utf8.count)
        try a.notify(.avatarChanged(username: "leo", userId: nil, rid: nil, discussions: []))
        try await quietWindow(0.05)
        XCTAssertEqual(shown(avatar), .bitmap)
        XCTAssertEqual(a.assets.count, 1)

        try await publish(a, .signedIn, .connecting, user: "alice")
        a.onAsset { _ in throw FfiError.Network(reason: "down") }
        try await waitUntil("the failure") { shown("/file") == .failed }
        a.onAsset { Records.asset($0) }
        try await publish(a, .signedIn, .online, user: "alice")
        try await waitUntil("asked again") { shown("/file") == .bitmap }

        app.scene(.background)
        XCTAssertEqual(ofMessages.bytes, 0)
        XCTAssertEqual(shown("/other"), .loading)
        try await quietWindow(0.05)
        XCTAssertEqual(a.assets.count, 3)
        app.scene(.active)
        try await waitUntil("asked in front") { shown("/other") == .bitmap }

        a.onAsset { _ in throw FfiError.NotSignedIn }
        try await publish(a, .signedOut(reason: .forceLogout))
        XCTAssertNotEqual(shown("/other"), .bitmap)
        XCTAssertEqual(ofMessages.bytes, 0)
        let count = a.assets.count
        try await closeInTime(app)
        XCTAssertEqual(shown("/last"), .loading)
        try await quietWindow(0.05)
        XCTAssertLessThanOrEqual(a.assets.count, count + 1)
        XCTAssertFalse(a.assets.contains("/last"))
    }

    /// The servers' own emoji hear of the accounts as the others do.
    func testTheEmojiFollowTheAccounts() async throws {
        let row = RowPictures<String>()
        func shown(_ address: String) -> PictureShown {
            row.emoji.look(EmojiLook(address: address), inLargestText: false, from: emoji, server: "a").shown
        }
        try await waitUntil("the picture") { shown("/tea") == .bitmap }
        try await publish(a, .signedIn, .connecting, user: "alice")
        a.onAsset { _ in throw FfiError.Network(reason: "down") }
        try await waitUntil("the failure") { shown("/cup") == .failed }
        a.onAsset { Records.asset($0) }
        try await publish(a, .signedIn, .online, user: "alice")
        try await waitUntil("asked again") { shown("/cup") == .bitmap }
        app.scene(.background)
        XCTAssertEqual(emoji.bytes, 0)
        app.scene(.active)
        try await waitUntil("asked in front") { shown("/pot") == .bitmap }
        a.onAsset { _ in throw FfiError.NotSignedIn }
        try await publish(a, .signedOut(reason: .forceLogout))
        XCTAssertNotEqual(shown("/pot"), .bitmap)
        XCTAssertEqual(emoji.bytes, 0)
        let count = a.assets.count
        try await closeInTime(app)
        XCTAssertEqual(shown("/last"), .loading)
        try await quietWindow(0.05)
        XCTAssertLessThanOrEqual(a.assets.count, count + 1)
    }

    /// Swift cannot stop a download; nothing new begins after it.
    func testCloseWaitsForTheDownloadUnderWay() async throws {
        let gate = Gate()
        a.onAsset {
            await gate.pass()
            return Records.asset($0)
        }
        for number in 0..<6 { XCTAssertNil(ask("/avatar/\(number)", for: UUID())) }
        try await waitUntil("under way") { a.assets.count == 4 }
        var isClosed = false
        let app = app!
        let close = Task {
            await app.close()
            isClosed = true
        }
        try await quietWindow(0.05)
        XCTAssertFalse(isClosed)
        gate.open()
        try await FakeLife.returns("the close") { await close.value }
        XCTAssertEqual(a.assets.count, 4)
        XCTAssertEqual(pictures.bytes, 0)
        XCTAssertNil(ask("/avatar/0"))
    }
}
