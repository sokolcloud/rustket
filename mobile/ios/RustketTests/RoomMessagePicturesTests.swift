import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// What the app's root gives to the rooms: two loaders, each for its own pictures, and what the system wants of them.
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
}
