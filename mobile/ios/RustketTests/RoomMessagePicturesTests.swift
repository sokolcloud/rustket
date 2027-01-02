import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// What the app's root gives to the rooms: three loaders, each for its own pictures, and what the system wants of them.
@MainActor
final class RoomMessagePicturesTests: XCTestCase {
    private var stage: RoomStage!

    override func tearDown() async throws {
        try await stage?.close()
        stage = nil
    }

    private func asset(_ width: Int, _ height: Int) -> Asset {
        PictureStage.png(PictureStage.image(width, height))
    }

    func testThePicturesOfMessagesHaveTheirOwnLoader() async throws {
        let pictures = PictureLoaders()
        stage = try await RoomStage(
            rooms: [Records.row(RoomStage.rid)], pictures: pictures)
        let (avatar, picture) = (asset(8, 8), asset(40, 20))
        stage.account.onAsset { $0 == "/p" ? picture : avatar }
        let row = RowRecords.row(RowRecords.plain("one"), attachments: [RowRecords.image(url: "/p")]).named("1")
        try await stage.open(Records.timeline([row]))
        // Whole; the other loader would have cut a square out of its middle.
        try await waitUntil("the picture") { pictures.messages.bytes == 40 * 20 * 4 }
        try await waitUntil("an avatar") { pictures.avatars.bytes > 0 }
        XCTAssertEqual(stage.account.assets.count { $0 == "/p" }, 1)
        NotificationCenter.default.post(
            name: UIApplication.didReceiveMemoryWarningNotification, object: UIApplication.shared)
        try await waitUntil("the memory is free") { pictures.messages.bytes == 0 && pictures.avatars.bytes == 0 }
    }

    func testTheEmojiOfTheServerHaveTheirOwnLoader() async throws {
        let pictures = PictureLoaders()
        stage = try await RoomStage(rooms: [Records.row(RoomStage.rid)], pictures: pictures)
        let (avatar, emoji) = (asset(8, 8), asset(40, 20))
        stage.account.onAsset { $0.hasPrefix("/e/") ? emoji : avatar }
        let body = MessageBody.rich(
            text: RichText(blocks: [RowRecords.block(.paragraph, RowRecords.own())]), textCut: false)
        let row = RowRecords.row(body, reactions: [RowRecords.reaction(":tea:", key: ":tea:", imageUrl: "/e/tea")])
        try await stage.open(Records.timeline([row.named("1")]))
        // In a clear square.
        try await waitUntil("the emoji") { pictures.emoji.bytes == 40 * 40 * 4 }
        XCTAssertEqual(stage.account.assets.count { $0 == "/e/tea" }, 1)
        XCTAssertEqual(pictures.messages.bytes, 0)
        NotificationCenter.default.post(
            name: UIApplication.didReceiveMemoryWarningNotification, object: UIApplication.shared)
        try await waitUntil("the memory is free") { pictures.emoji.bytes == 0 }
    }

    /// A sheet is outside the page, and gets its loader by another way. Its heads want their picture as long as they
    /// are on screen.
    func testWhoReactedHasThePictures() async throws {
        let pictures = PictureLoaders()
        stage = try await RoomStage(rooms: [Records.row(RoomStage.rid)], pictures: pictures)
        let asset = asset(40, 20)
        stage.account.onAsset { _ in asset }
        let row = RowRecords.row(RowRecords.plain("one"), reactions: [RowRecords.reaction("👍")]).named("1")
        let room = try await stage.open(Records.timeline([row]))
        room.onWho { _ in
            let people = (0..<60).map { Reactor(username: "user\($0)", name: "Person \($0)", avatarUrl: "") }
            let users = ReactionUsers(
                key: ":cup:", emoji: ":cup:", imageUrl: "/e/cup", count: 60, mine: false, users: people, moreUsers: 0)
            return WhoReacted(reactions: [users], moreReactions: 0)
        }
        let acts = try XCTUnwrap(stage.controller).drawing.acts
        acts.showWho("1")
        try await waitUntil("its picture") { pictures.emoji.bytes > 0 && pictures.emoji.wanted == 1 }
        XCTAssertEqual(stage.account.assets.count { $0 == "/e/cup" }, 1)
        func scroll(_ view: UIView) -> UIScrollView? {
            (view as? UIScrollView) ?? view.subviews.lazy.compactMap(scroll).first
        }
        let sheet = try XCTUnwrap(stage.window.rootViewController?.presentedOver.last)
        try await waitUntil("the sheet stands") { !sheet.isBeingPresented }
        let list = try XCTUnwrap(scroll(sheet.view))
        list.contentOffset.y = 1500
        try await waitUntil("its head is away") { pictures.emoji.wanted == 0 }
        list.contentOffset.y = -list.adjustedContentInset.top
        try await waitUntil("its head is back") { pictures.emoji.wanted == 1 }
        stage.model?.closeOver()
        try await waitUntil("the sheet has gone") { pictures.emoji.wanted == 0 }
    }
}
