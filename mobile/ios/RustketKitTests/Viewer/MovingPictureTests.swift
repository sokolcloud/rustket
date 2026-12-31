import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// Files as short as they can be, with all that says how many pictures are in them.
enum PictureBytes {
    static let png = Data([0x89]) + Data("PNG\r\n\u{1A}\n".utf8)

    static func big(_ value: Int) -> Data { Data([24, 16, 8, 0].map { UInt8(truncatingIfNeeded: value >> $0) }) }

    static func little(_ value: Int) -> Data { Data([0, 8, 16, 24].map { UInt8(truncatingIfNeeded: value >> $0) }) }

    static func chunk(_ name: String, _ body: Data) -> Data {
        big(body.count) + Data(name.utf8) + body + Data(count: 4)
    }

    static func png(frames: Int?, text: Int = 0) -> Data {
        png + chunk("IHDR", Data(count: 13)) + chunk("tEXt", Data(count: text))
            + (frames.map { chunk("acTL", big($0) + big(0)) } ?? Data()) + chunk("IDAT", Data(count: 9))
    }

    static func gif(frames: Int) -> Data {
        let frame =
            Data([0x21, 0xF9, 4, 0, 0, 0, 0, 0]) + Data([0x2C]) + Data(count: 8) + Data([0x80]) + Data(count: 6)
            + Data([2, 3, 1, 2, 3, 0])
        return Data("GIF89a".utf8) + Data([1, 0, 1, 0, 0x81, 0, 0]) + Data(count: 12)
            + (0..<frames).reduce(Data()) { all, _ in all + frame } + Data([0x3B])
    }

    static func webP(frames: Int, flags: UInt8 = 2) -> Data {
        func part(_ name: String, _ body: Data) -> Data {
            Data(name.utf8) + little(body.count) + body + Data(count: body.count & 1)
        }
        let parts =
            part("VP8X", Data([flags]) + Data(count: 9)) + part("ANIM", Data(count: 6))
            + (0..<frames).reduce(Data()) { all, _ in all + part("ANMF", Data(count: 21)) }
        return Data("RIFF".utf8) + little(4 + parts.count) + Data("WEBP".utf8) + parts
    }
}

final class MovingPictureTests: XCTestCase {
    private func moves(_ file: Data) -> Bool { MovingPicture.moves(file, size: UInt64(file.count)) }

    func testMoreThanOnePictureMoves() {
        XCTAssertTrue(moves(PictureBytes.gif(frames: 2)))
        XCTAssertFalse(moves(PictureBytes.gif(frames: 1)))
        XCTAssertTrue(moves(PictureBytes.png(frames: 3)))
        XCTAssertFalse(moves(PictureBytes.png(frames: 1)))
        XCTAssertFalse(moves(PictureBytes.png(frames: nil)))
        XCTAssertTrue(moves(PictureBytes.webP(frames: 2)))
        XCTAssertFalse(moves(PictureBytes.webP(frames: 1)))
        XCTAssertFalse(moves(PictureBytes.webP(frames: 2, flags: 0)))
        XCTAssertFalse(moves(Data([0xFF, 0xD8, 0xFF, 0xE0])))
    }

    /// The second picture of a WebP may begin far behind what is read of it.
    func testTheStartOfAWebPIsEnough() {
        let start = PictureBytes.webP(frames: 1)
        var long = start
        long.replaceSubrange(4..<8, with: PictureBytes.little(90_000_000))
        XCTAssertTrue(MovingPicture.moves(long, size: 90_000_008))
        XCTAssertFalse(MovingPicture.moves(long, size: UInt64(start.count)), "the file is shorter than it says")
    }

    func testABrokenOneDoesNotMove() {
        for file in [PictureBytes.gif(frames: 2), PictureBytes.png(frames: 2), PictureBytes.webP(frames: 2)] {
            for length in 0..<file.count { _ = MovingPicture.moves(file.prefix(length), size: .max) }
            var seed: UInt32 = 7
            for _ in 0..<2000 {
                var broken = file
                for _ in 0..<3 {
                    seed = seed &* 1_664_525 &+ 1_013_904_223
                    broken[Int(seed >> 8) % broken.count] = UInt8(truncatingIfNeeded: seed >> 3)
                }
                _ = moves(broken)
            }
        }
        // A chunk that says it is longer than any file.
        XCTAssertFalse(moves(PictureBytes.png + PictureBytes.big(-1) + Data("tEXt".utf8)))
    }

    func testOnlyTheStartIsRead() {
        XCTAssertTrue(moves(PictureBytes.png(frames: 2, text: MovingPicture.most - 1000)))
        XCTAssertFalse(moves(PictureBytes.png(frames: 2, text: MovingPicture.most)))
    }

    func testNotByItselfWithReducedMotion() {
        XCTAssertTrue(MovingPicture.startsAlone(reducesMotion: false))
        XCTAssertFalse(MovingPicture.startsAlone(reducesMotion: true))
        XCTAssertEqual(MovingPicture.button(isPlaying: true), L10n.mobile_viewer_pause)
        XCTAssertEqual(MovingPicture.button(isPlaying: false), L10n.mobile_viewer_play)
    }
}
