import AVFoundation
import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The player in the row of a sound, over the phone's own.
@MainActor
final class SoundRowTests: FileTestCase {
    private func openSound(_ seconds: Int = 40, before: Int = 6, after: Int = 0) async throws {
        give("s.wav", Self.wav(seconds), "audio/wav")
        try await open(words(0..<before) + [file("s", "s.wav", .audio)] + words(50..<50 + after, at: 3_000_000))
    }

    private var phase: SoundModel.Phase? { model.files.sound(at: at("s")) }

    private func play() async throws {
        acts.tapFile(at("s"))
        try await waitUntil("it plays") { self.phase == .playing && self.model.files.position(at: self.at("s")) > 0 }
    }

    private func ear() throws -> Ear.Element {
        let list = try XCTUnwrap(stage.controller?.view)
        return try XCTUnwrap(Ear.elements(list).first { $0.id == "row.s.file.0.player" })
    }

    func testItPlaysInItsRowAndNothingMoves() async throws {
        try await openSound(after: 3)
        let recorder = TimelineRecorder(try XCTUnwrap(stage.controller))
        recorder.start()
        let before = try stage.now()
        var rows = 0
        RowView.heard = { _ in rows += 1 }
        try await play()
        XCTAssertEqual(PhoneAudio.isTaken, true)
        XCTAssertEqual(AVAudioSession.sharedInstance().category, .playback)
        try await waitUntil("a second") { self.model.files.position(at: self.at("s")) > 1.2 }
        acts.tapFile(at("s"))
        XCTAssertEqual(phase, .paused)
        let still = model.files.position(at: at("s"))
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(model.files.position(at: at("s")), still, accuracy: 0.05)
        XCTAssertEqual(presented.count, 0)
        XCTAssertEqual(rows, 0, "the row is not drawn for it")
        stands(recorder, before)
    }

    func testAtItsEndItGivesTheSoundBack() async throws {
        try await openSound(1)
        try await play()
        try await waitUntil("the end") { self.phase == .paused }
        XCTAssertFalse(PhoneAudio.isTaken)
        XCTAssertEqual(model.files.position(at: at("s")), 0)
        try await play()
    }

    func testItGoesOnWhenItsRowLeavesTheScreenAndEndsWithItsPage() async throws {
        try await openSound(after: 60)
        let list = try XCTUnwrap(stage.controller).list
        list.contentOffset.y = -list.adjustedContentInset.top
        try await waitUntil("in sight") { self.stage.controller?.cell("m:s") != nil }
        try await play()
        list.contentOffset.y = list.contentSize.height - list.bounds.height
        try await waitUntil("out of sight") { self.stage.controller?.cell("m:s") == nil }
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(phase, .playing)
        stage.app.setPath([], for: "a")
        try await waitUntil("silent") { !PhoneAudio.isTaken }
    }

    func testItEndsUnderAThreadsPage() async throws {
        try await openSound()
        let model = model
        try await play()
        stage.app.openThread(of: "w0", in: model)
        try await waitUntil("silent") { !PhoneAudio.isTaken }
        XCTAssertNil(model.files.sound(at: at("s")))
    }

    func testItEndsForAFilm() async throws {
        give("s.wav", Self.wav(40), "audio/wav")
        try give(mock: "ball.mp4", "video/mp4")
        try await open([file("s", "s.wav", .audio), file("f", "ball.mp4", .video, at: 2_000_001)])
        try await play()
        acts.tapFile(at("f"))
        try await waitUntil("the film") { self.handed != nil }
        XCTAssertNil(phase)
        model.closeOver()
        try await waitNothing()
    }

    /// A call, and headphones that are pulled out. Neither lets it go on by itself afterwards.
    func testThePhoneHoldsIt() async throws {
        try await openSound()
        let center = NotificationCenter.default
        let session = AVAudioSession.sharedInstance()
        let ways: [(NSNotification.Name, [String: UInt])] = [
            (
                AVAudioSession.interruptionNotification,
                [AVAudioSessionInterruptionTypeKey: AVAudioSession.InterruptionType.began.rawValue]
            ),
            (
                AVAudioSession.routeChangeNotification,
                [
                    AVAudioSessionRouteChangeReasonKey:
                        AVAudioSession.RouteChangeReason.oldDeviceUnavailable.rawValue
                ]
            ),
        ]
        for (name, info) in ways {
            try await play()
            center.post(name: name, object: session, userInfo: info)
            try await waitUntil("held") { self.phase == .paused }
            XCTAssertFalse(PhoneAudio.isTaken)
            center.post(
                name: AVAudioSession.interruptionNotification, object: session,
                userInfo: [AVAudioSessionInterruptionTypeKey: AVAudioSession.InterruptionType.ended.rawValue])
            try await Task.sleep(for: .milliseconds(200))
            XCTAssertEqual(phase, .paused)
        }
    }

    func testInTheBackgroundItIsSilent() async throws {
        try await openSound()
        try await play()
        stage.app.scene(.inactive)
        stage.app.scene(.background)
        XCTAssertEqual(phase, .paused)
        XCTAssertFalse(PhoneAudio.isTaken)
        stage.app.scene(.active)
    }

    func testABrokenSoundSaysSo() async throws {
        give("s.wav", Data(repeating: 7, count: 4000), "audio/wav")
        try await open([file("s", "s.wav", .audio)])
        var said: [LocalizedText] = []
        Say.said = { said.append($0) }
        acts.tapFile(at("s"))
        try await waitUntil("failed, now \(String(describing: phase))") { self.phase == .failed }
        XCTAssertEqual(said, [L10n.room_timeline_unsupported_media])
        XCTAssertEqual(try value("s"), "This file type can't be played here; save it instead")
        XCTAssertFalse(PhoneAudio.isTaken)
    }

    /// The row is one element, and its player another one whose bar can be moved.
    func testByEarThePlayerIsAnAdjustableValue() async throws {
        try await openSound()
        XCTAssertTrue(try ear().object.accessibilityTraits.contains(.adjustable))
        XCTAssertEqual(try ear().label, "Play, s.wav")
        XCTAssertTrue(try ear().activate())
        try await waitUntil("it plays") { self.phase == .playing }
        try await waitUntil("its name") { (try? self.ear().label) == "Pause, s.wav" }
        XCTAssertTrue(try ear().activate())
        XCTAssertEqual(phase, .paused)
        model.files.seek(at: at("s"), to: 10)
        try ear().object.accessibilityIncrement()
        XCTAssertEqual(model.files.position(at: at("s")), 14, accuracy: 0.1)
        try await waitUntil("its value") {
            (try? self.ear().object.accessibilityValue) == "Paused, 14 seconds of 40 seconds"
        }
        try ear().object.accessibilityDecrement()
        XCTAssertEqual(model.files.position(at: at("s")), 10, accuracy: 0.1)
    }

    func testASoundThatIsCalledAFileHasItsPage() async throws {
        give("s.bin", Self.wav(40), "audio/wav")
        try await open([file("s", "s.bin")])
        acts.tapFile(at("s"))
        let sheet = try await page(HostedPage.self)
        try await waitUntil("it plays") { self.phase == .playing }
        try await waitUntil("its button") { Ear.element("player.play", in: sheet.view)?.label == "Pause" }
        XCTAssertNotNil(Ear.element("player.place", in: sheet.view))
        XCTAssertTrue(try XCTUnwrap(Ear.element("player.play", in: sheet.view)).activate())
        try await waitUntil("paused") { self.phase == .paused }
        sheet.dismiss(animated: true)
        try await waitNothing()
        XCTAssertFalse(PhoneAudio.isTaken)
    }
}
