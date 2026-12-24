import ImageIO
import RustketCore
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import RustketApp

/// What the app makes of a file that a server gives as an avatar.
final class PicturesTests: XCTestCase {
    private func image(_ width: Int, _ height: Int) -> UIImage {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        // The left half red, the right one blue.
        return UIGraphicsImageRenderer(size: CGSize(width: width, height: height), format: format).image { context in
            UIColor.red.setFill()
            context.fill(CGRect(x: 0, y: 0, width: width, height: height))
            UIColor.blue.setFill()
            context.fill(CGRect(x: width / 2, y: 0, width: width, height: height))
        }
    }

    private func decode(_ bytes: Data?, type: String? = nil) async throws -> CGImage? {
        let asset = Asset(bytes: try XCTUnwrap(bytes), contentType: type, letter: nil)
        return await Pictures.decode(asset, pixels: 132)?.cgImage
    }

    private func file(_ type: UTType, _ image: UIImage, _ facts: [CFString: Any] = [:]) throws -> Data {
        let data = NSMutableData()
        let file = try XCTUnwrap(CGImageDestinationCreateWithData(data, type.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(file, try XCTUnwrap(image.cgImage), facts as CFDictionary)
        XCTAssertTrue(CGImageDestinationFinalize(file), type.identifier)
        return data as Data
    }

    /// Whatever the server calls the file.
    func testOnlyTheKindsOfTheWebAreDecoded() async throws {
        let small = image(400, 200)
        for type in [UTType.png, .jpeg, .gif] {
            let picture = try await decode(file(type, small), type: "image/x")
            XCTAssertEqual(picture?.width, 132, type.identifier)
        }
        // A pixel each, with loss and without.
        for text in [
            "UklGRiIAAABXRUJQVlA4IBYAAAAwAQCdASoBAAEADsD+JaQAA3AAAAAA",
            "UklGRhoAAABXRUJQVlA4TA0AAAAvAAAAEAcQERGIiP4HAA==",
        ] {
            let picture = try await decode(Data(base64Encoded: text), type: "image/x")
            XCTAssertEqual(picture?.width, 1, "WebP")
        }
        for type in [UTType.tiff, .bmp, .heic] {
            let picture = try await decode(file(type, small), type: "image/png")
            XCTAssertNil(picture, type.identifier)
        }
    }

    /// An interlaced one is unpacked whole, whatever its size will be.
    func testWhatIsUnpackedWholeHasLessPixels() async throws {
        let interlaced = [kCGImagePropertyPNGDictionary: [kCGImagePropertyPNGInterlaceType: 1]]
        for (side, isShown) in [(2000, true), (5100, false)] {
            let whole = try await decode(file(.png, image(side, side), interlaced))
            XCTAssertEqual(whole != nil, isShown, "\(side)")
            let rows = try await decode(file(.png, image(side, side)))
            XCTAssertNotNil(rows, "\(side)")
        }
    }

    /// As phones save it: the sensor's picture and a word how it was held.
    func testATurnedPhotoIsUpright() async throws {
        let decoded = try await decode(file(.jpeg, image(400, 200), [kCGImagePropertyOrientation: 6]))
        let picture = try XCTUnwrap(decoded)
        let top = try Pixel(picture, x: 66, y: 20)
        let bottom = try Pixel(picture, x: 66, y: 112)
        XCTAssertTrue(top.red > 200 && top.blue < 60, "the upper half")
        XCTAssertTrue(bottom.blue > 200 && bottom.red < 60, "the lower half")
    }

    func testAPictureBecomesASmallSquare() async throws {
        let files: [(String, Data?)] = [
            ("PNG", image(400, 400).pngData()), ("JPEG", image(400, 400).jpegData(compressionQuality: 0.9)),
            ("wide", image(800, 400).pngData()), ("high", image(400, 1000).jpegData(compressionQuality: 0.9)),
            ("very wide", image(9000, 300).pngData()),
            ("a photo of 48 megapixels", image(8064, 6048).jpegData(compressionQuality: 0.5)),
        ]
        for (what, file) in files {
            let picture = try await decode(file)
            XCTAssertEqual(picture?.width, 132, what)
            XCTAssertEqual(picture?.height, 132, what)
        }
    }

    func testASmallPictureIsNotBlownUp() async throws {
        let square = try await decode(image(40, 40).pngData())
        XCTAssertEqual(square?.width, 40)
        let wide = try await decode(image(90, 40).pngData())
        XCTAssertEqual(wide?.width, 40)
        XCTAssertEqual(wide?.height, 40)
    }

    /// The middle of a wide picture: half of it red, half blue.
    func testTheMiddleIsKept() async throws {
        let decoded = try await decode(image(800, 400).pngData())
        let picture = try XCTUnwrap(decoded)
        let left = try Pixel(picture, x: 20, y: 66)
        let right = try Pixel(picture, x: 112, y: 66)
        XCTAssertTrue(left.red > 200 && left.blue < 60, "left")
        XCTAssertTrue(right.blue > 200 && right.red < 60, "right")
    }

    func testWhatIsTooLargeIsNotDecoded() async throws {
        let largest = try await decode(image(10_000, 20).pngData())
        XCTAssertNotNil(largest)
        for (width, height) in [(10_001, 20), (20, 10_001)] {
            let picture = try await decode(image(width, height).pngData())
            XCTAssertNil(picture, "\(width) x \(height)")
        }
    }

    func testWhatIsNoPictureIsNone() async throws {
        let png = try XCTUnwrap(image(400, 400).pngData())
        let jpeg = try XCTUnwrap(image(400, 400).jpegData(compressionQuality: 0.9))
        let svg = Data(
            ##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9"><rect width="9" height="9"/></svg>"##.utf8)
        let pdf = UIGraphicsPDFRenderer(bounds: CGRect(x: 0, y: 0, width: 90, height: 90)).pdfData { $0.beginPage() }
        let files: [(String, Data)] = [
            ("empty", Data()), ("text", Data("not found".utf8)), ("SVG", svg), ("PDF", pdf),
            ("the head of a PNG", png.prefix(33)), ("the head of a JPEG", jpeg.prefix(100)),
            ("noise behind the head", png.prefix(33) + Data(repeating: 0x5A, count: 400)),
        ]
        for (what, file) in files {
            for type in [nil, "image/png"] {
                let picture = try await decode(file, type: type)
                XCTAssertNil(picture, what)
            }
        }
    }

    func testItRunsOffTheMainActor() async throws {
        let file = try XCTUnwrap(image(400, 400).pngData())
        // The main thread is taken: a decoder that needed it would never end.
        let asset = Asset(bytes: file, contentType: nil, letter: nil)
        let ended = DispatchSemaphore(value: 0)
        Task.detached(priority: .userInitiated) {
            _ = await Pictures.decode(asset, pixels: 132)
            ended.signal()
        }
        let result = await MainActor.run { ended.wait(timeout: .now() + 20) }
        XCTAssertEqual(result, .success)
    }
}
