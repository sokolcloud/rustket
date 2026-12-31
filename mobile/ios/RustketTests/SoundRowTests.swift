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
        XCTAssertEqual(said, [L10n.mobile_audio_unplayable])
        XCTAssertEqual(try value("s"), "This audio file can't be played here; share it to open it in another app.")
        XCTAssertFalse(PhoneAudio.isTaken)
    }

    private func bar() throws -> UISlider {
        func all(_ view: UIView) -> [UISlider] { (view as? UISlider).map { [$0] } ?? view.subviews.flatMap(all) }
        return try XCTUnwrap(all(stage.window).first { $0.window != nil })
    }

    /// Where its thumb is on the window, at this share of the bar.
    private func thumb(_ share: Double) throws -> CGPoint {
        let bar = try bar()
        let track = bar.convert(bar.trackRect(forBounds: bar.bounds), to: nil)
        return CGPoint(x: track.minX + 14 + (track.width - 28) * share, y: track.midY)
    }

    func testAFingerMovesTheBarAndItGoesOnFromThere() async throws {
        try await openSound()
        try await play()
        let place = model.files.position(at: at("s"))
        let from = try thumb(place / 40)
        try await TestFinger.drag((0...20).map { CGPoint(x: from.x + CGFloat($0) * 4, y: from.y) }, in: stage.window) {
            XCTAssertLessThan(self.model.files.position(at: self.at("s")), place + 3, "not before it is let go")
        }
        // By playing alone it would come so far only later.
        try await waitUntil("there", timeout: 3) { self.model.files.position(at: self.at("s")) > place + 10 }
        XCTAssertEqual(phase, .playing)
        // The system counts its bar from 0 to 1.
        let bar = try bar()
        let shown = Double(bar.value) * 40
        XCTAssertGreaterThan(shown, place + 10)
        try await waitUntil("the bar goes on") { Double(bar.value) * 40 > shown + 0.5 }
        XCTAssertEqual(Double(bar.value) * 40, model.files.position(at: at("s")), accuracy: 1)
    }

    func testTheBarIsDrawnAgainOnlyWhileItPlays() async throws {
        try await openSound()
        var draws = 0
        SoundBar.heard = { draws += 1 }
        func rests(_ what: String) async throws {
            try await Task.sleep(for: .milliseconds(300))
            draws = 0
            try await Task.sleep(for: .milliseconds(1200))
            XCTAssertLessThanOrEqual(draws, 1, what)
        }
        try await rests("never played")
        try await play()
        draws = 0
        try await waitUntil("it is drawn") { draws >= 4 }
        acts.tapFile(at("s"))
        XCTAssertEqual(phase, .paused)
        try await rests("paused")
    }

    /// Its finger holds the place. Beside the bar the message has its menu.
    func testAFingerThatRestsOnTheBarOpensNoMenu() async throws {
        try await openSound()
        try await play()
        let list = try XCTUnwrap(stage.controller)
        let beside = CGPoint(x: try line("s").midX, y: try bar().convert(try bar().bounds, to: nil).minY - 20)
        for share in [model.files.position(at: at("s")) / 40, 0.7] {
            try await rest(at: try thumb(share))
            try await Task.sleep(for: .milliseconds(500))
            XCTAssertFalse(list.witness.hasMenu, "at \(share)")
        }
        try await rest(at: beside)
        try await waitUntil("the menu") { list.witness.hasMenu && !self.labels("Share file").isEmpty }
        list.menu?.close()
        try await waitUntil("it is gone") { !list.witness.hasMenu }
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
