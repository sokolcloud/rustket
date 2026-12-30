import ImageIO
import RustketCore
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import RustketApp
@testable import RustketKit

/// What the app makes of a file that somebody has sent as a picture.
@MainActor
final class WholePictureTests: XCTestCase {
    private func made(_ asset: Asset, _ pixels: Int) async -> CGImage? {
        await Pictures.whole(asset, pixels: pixels)?.cgImage
    }

    private func file(_ image: CGImage, _ type: UTType = .png, _ facts: [CFString: Any] = [:]) throws -> Asset {
        let data = NSMutableData()
        let file = try XCTUnwrap(CGImageDestinationCreateWithData(data, type.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(file, image, facts as CFDictionary)
        XCTAssertTrue(CGImageDestinationFinalize(file))
        return PictureStage.asset(data as Data)
    }

    func testAPictureIsWholeAndNeverGrows() async throws {
        let sizes: [(Int, Int, Int, Int, Int)] = [
            (400, 200, 100, 100, 50), (200, 400, 100, 50, 100), (400, 200, 1000, 400, 200), (8, 8, 48, 8, 8),
        ]
        for (width, height, pixels, wide, high) in sizes {
            let asset = PictureStage.png(PictureStage.image(width, height))
            let picture = await made(asset, pixels)
            XCTAssertEqual([picture?.width, picture?.height], [wide, high], "\(width) × \(height) for \(pixels)")
        }
        // Thinner than a pixel once it is small.
        for (width, height) in [(10_000, 1), (1, 10_000)] {
            let picture = await made(PictureStage.png(PictureStage.image(width, height)), 840)
            XCTAssertEqual(picture.map { max($0.width, $0.height) }, 840)
            XCTAssertEqual(picture.map { min($0.width, $0.height) }, 1)
        }
    }

    func testAPictureIsUpright() async throws {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        let halves = UIGraphicsImageRenderer(size: CGSize(width: 400, height: 200), format: format).image {
            UIColor.red.setFill()
            $0.fill(CGRect(x: 0, y: 0, width: 200, height: 200))
            UIColor.blue.setFill()
            $0.fill(CGRect(x: 200, y: 0, width: 200, height: 200))
        }
        // The camera was held on its side.
        let asset = try file(try XCTUnwrap(halves.cgImage), .jpeg, [kCGImagePropertyOrientation: 6])
        let turned = await made(asset, 100)
        let picture = try XCTUnwrap(turned)
        XCTAssertEqual([picture.width, picture.height], [50, 100])
        XCTAssertGreaterThan(try Pixel(picture, x: 25, y: 20).red, 200)
        XCTAssertGreaterThan(try Pixel(picture, x: 25, y: 80).blue, 200)
    }

    func testAPictureTakesFourBytesAPixelAndThatIsWhatIsCounted() async throws {
        let space = try XCTUnwrap(CGColorSpace(name: CGColorSpace.displayP3))
        let context = try XCTUnwrap(
            CGContext(
                data: nil, width: 320, height: 200, bitsPerComponent: 16, bytesPerRow: 0, space: space,
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        context.fill(CGRect(x: 0, y: 0, width: 320, height: 200))
        let deep = try XCTUnwrap(context.makeImage())
        XCTAssertEqual(deep.bitsPerComponent, 16)
        let whole = await Pictures.whole(try file(deep), pixels: 1000)
        let picture = try XCTUnwrap(whole)
        XCTAssertEqual(picture.cgImage?.bitsPerComponent, 8)
        XCTAssertEqual(picture.cgImage?.bitsPerPixel, 32)
        XCTAssertGreaterThanOrEqual(Pictures.bytes(picture), 320 * 200 * 4)
        XCTAssertLessThan(Pictures.bytes(picture), 320 * 200 * 5)
    }

    func testTheKindsOfTheMockServer() async throws {
        for name in ["bench.jpg", "ladder.jpg", "dot.png", "cup-red.jpg", "clock.gif", "clock.webp"] {
            let picture = await made(try PictureStage.file(name), 840)
            XCTAssertNotNil(picture, name)
        }
        for name in ["broken.jpg", "drawing.svg", "plan.pdf", "notes.txt"] {
            let picture = await made(try PictureStage.file(name), 840)
            XCTAssertNil(picture, name)
        }
    }
}
