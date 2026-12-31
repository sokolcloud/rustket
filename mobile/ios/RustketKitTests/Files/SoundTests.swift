import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// The sounds of the rooms: one at a time, and none without its page.
@MainActor
final class SoundTests: WritingAppTestCase {
    private let gate = Gate()
    private let first = FilePlace(message: "m1", number: 0)
    private let second = FilePlace(message: "m2", number: 0)

    override func tearDown() async throws {
        gate.open()
        sound.gate?.open()
        try await super.tearDown()
        XCTAssertFalse(sound.isPlaying, "nothing goes on after the app's end")
    }

    private func row(_ number: Int, media: FileMedia = .audio) -> MessageRow {
        Records.message(
            "m\(number)", at: Int64(number) * 1000,
            attachments: [RowRecords.file(name: "song\(number).mp3", media: media, url: "/file-upload/\(number)/s")])
    }

    private func gives(_ type: String = "audio/mpeg", held: Bool = false) {
        a.onDownload { [loadedFiles, gate] address in
            if held { await gate.pass() }
            let path = "/core\(address.url)"
            loadedFiles[path] = LoadedBytes.of(type)
            return DownloadedFile(path: path, contentType: type, size: 10)
        }
    }

    private func enter(_ rows: MessageRow...) async throws -> (model: RoomModel, room: FakeRoom) {
        let (model, room) = try await open()
        model.draw(in: Records.setting())
        try await publish(rows, in: room, model)
        return (model, room)
    }

    private func publish(
        _ rows: [MessageRow], in room: FakeRoom, _ model: RoomModel, version: UInt64 = 50
    ) async throws {
        try room.publish(Records.timeline(rows, version: version))
        try await waitUntil("drawn") { model.newest?.version == version }
    }

    private func plays(_ place: FilePlace, in model: RoomModel) async throws {
        XCTAssertEqual(model.files.tap(place), .audio)
        try await waitUntil("it plays") { model.files.sound(at: place) == .playing }
    }

    func testATapLoadsThenPlaysAndStandsStill() async throws {
        gives()
        let (model, _) = try await enter(row(1))
        XCTAssertNil(model.files.sound(at: first))
        try await plays(first, in: model)
        XCTAssertNil(model.files.handed)
        XCTAssertFalse(model.isCovered)
        XCTAssertEqual(model.files.length(at: first), 80)
        sound.position = 12
        XCTAssertEqual(model.files.position(at: first), 12)
        model.files.tap(first)
        XCTAssertEqual(model.files.sound(at: first), .paused)
        XCTAssertFalse(sound.isPlaying)
        model.files.seek(at: first, to: 40)
        XCTAssertEqual(model.files.position(at: first), 40)
        model.files.tap(first)
        XCTAssertEqual(model.files.sound(at: first), .playing)
        XCTAssertEqual(a.downloads.count, 1)
        XCTAssertEqual(sound.calls.filter { $0.hasPrefix("open") }.count, 1)
    }

    func testASecondSoundEndsTheFirstAlreadyWhileItLoads() async throws {
        gives()
        let (model, _) = try await enter(row(1), row(2))
        try await plays(first, in: model)
        gives(held: true)
        model.files.tap(second)
        XCTAssertNil(model.files.sound(at: first))
        XCTAssertFalse(sound.isPlaying)
        gate.open()
        try await waitUntil("the second plays") { model.files.sound(at: second) == .playing }
        XCTAssertNil(model.files.sound(at: first))
    }

    func testATapWhileItLoadsStopsThat() async throws {
        gives(held: true)
        let (model, _) = try await enter(row(1))
        var said: [FileSaid] = []
        model.files.says = { said.append($0) }
        model.files.tap(first)
        model.files.tap(first)
        XCTAssertEqual(said, [.sentence(L10n.mobile_error_cancelled)])
        gate.open()
        try await quietWindow(0.1)
        XCTAssertNil(model.files.sound(at: first))
        XCTAssertEqual(sound.calls, [])
    }

    func testATapWhileThePhoneReadsItStopsThat() async throws {
        gives()
        let held = Gate()
        sound.gate = held
        let (model, _) = try await enter(row(1))
        model.files.tap(first)
        try await waitUntil("it is read") { model.files.sound(at: first) == .loading }
        model.files.tap(first)
        XCTAssertNil(model.files.sound(at: first))
        held.open()
        try await quietWindow(0.1)
        XCTAssertFalse(sound.isPlaying)
        XCTAssertFalse(sound.calls.contains("play"))
    }

    func testAtItsEndItStandsAtItsStartAndGivesTheSoundBack() async throws {
        gives()
        let (model, _) = try await enter(row(1))
        try await plays(first, in: model)
        sound.position = 80
        _ = sound.take()
        sound.told(.ended)
        XCTAssertEqual(model.files.sound(at: first), .paused)
        XCTAssertEqual(model.files.position(at: first), 0)
        XCTAssertEqual(sound.take(), ["seek 0.0", "rest"])
    }

    /// A call, or headphones that were pulled out: it does not go on by itself.
    func testWhatThePhoneHoldsStandsStillWhereItIs() async throws {
        gives()
        let (model, _) = try await enter(row(1))
        try await plays(first, in: model)
        sound.position = 7
        _ = sound.take()
        sound.told(.held)
        XCTAssertEqual(model.files.sound(at: first), .paused)
        XCTAssertEqual(model.files.position(at: first), 7)
        XCTAssertEqual(sound.take(), ["pause", "rest"])
    }

    /// A call has the sound: a file that was opened well is not called broken.
    func testWhatThePhoneDoesNotPlayNowStandsStillAndATapTriesAgain() async throws {
        gives()
        sound.plays = false
        let (model, _) = try await enter(row(1))
        var said: [FileSaid] = []
        model.files.says = { said.append($0) }
        model.files.tap(first)
        try await waitUntil("it was opened") { model.files.sound(at: first) == .paused }
        XCTAssertEqual(model.files.length(at: first), 80)
        XCTAssertEqual(sound.calls.suffix(2), ["play", "rest"], "nor does it keep the phone's sound")
        sound.plays = true
        model.files.tap(first)
        XCTAssertEqual(model.files.sound(at: first), .playing)
        sound.position = 12
        model.files.tap(first)
        sound.plays = false
        _ = sound.take()
        model.files.tap(first)
        XCTAssertEqual(model.files.sound(at: first), .paused)
        XCTAssertEqual(model.files.position(at: first), 12)
        XCTAssertEqual(sound.take(), ["play", "rest"], "and its file stays open")
        sound.plays = true
        model.files.tap(first)
        XCTAssertEqual(model.files.sound(at: first), .playing)
        XCTAssertEqual(said, [])
    }

    /// Another app can go on with its music.
    func testOneThatStandsStillGivesTheSoundBackInTheBackground() async throws {
        gives()
        let (model, _) = try await enter(row(1))
        try await plays(first, in: model)
        model.files.tap(first)
        _ = sound.take()
        app.scene(.inactive)
        app.scene(.background)
        XCTAssertEqual(sound.take(), ["rest"])
        XCTAssertEqual(model.files.sound(at: first), .paused)
        app.scene(.active)
    }

    func testInTheBackgroundNothingPlays() async throws {
        gives()
        let (model, _) = try await enter(row(1))
        try await plays(first, in: model)
        app.scene(.inactive)
        XCTAssertEqual(model.files.sound(at: first), .playing, "Notification Center takes nothing")
        app.scene(.background)
        XCTAssertEqual(model.files.sound(at: first), .paused)
        app.scene(.active)
        try await quietWindow(0.05)
        XCTAssertEqual(model.files.sound(at: first), .paused, "nor again by itself")
    }

    func testItEndsWithItsPage() async throws {
        gives()
        let (model, _) = try await enter(row(1))
        try await plays(first, in: model)
        app.openRooms.covered(by: .room(rid: "general"))
        XCTAssertEqual(model.files.sound(at: first), .playing)
        app.openRooms.covered(by: .room(rid: "random"))
        XCTAssertNil(model.files.sound(at: first))
        XCTAssertFalse(sound.isPlaying)
        try await plays(first, in: model)
        leave()
        XCTAssertFalse(sound.isPlaying)
    }

    func testItEndsWithTheSession() async throws {
        gives()
        let (model, _) = try await enter(row(1))
        try await plays(first, in: model)
        a.set(Records.state(3, id: "a", phase: .signedOut(reason: nil)))
        try a.publish()
        try await waitUntil("still") { !sound.isPlaying }
        XCTAssertNil(model.files.sound(at: first))
    }

    func testItEndsWithItsMessageAndFollowsItsNumber() async throws {
        gives()
        let (model, room) = try await enter(row(1), row(2))
        try await plays(first, in: model)
        let edited = Records.message(
            "m1", at: 1000, attachments: [RowRecords.file(name: "a.pdf", url: "/file-upload/9/a")] + row(1).attachments)
        try await publish([edited, row(2)], in: room, model, version: 51)
        XCTAssertEqual(model.files.sound(at: FilePlace(message: "m1", number: 1)), .playing)
        XCTAssertNil(model.files.sound(at: first))
        try await publish([row(2)], in: room, model, version: 52)
        XCTAssertFalse(sound.isPlaying)
    }

    func testAFilmEndsItAndADocumentDoesNot() async throws {
        gives()
        let (model, _) = try await enter(row(1), row(2, media: .other))
        try await plays(first, in: model)
        gives("application/pdf")
        model.files.tap(second)
        try await waitUntil("the page") { model.files.handed != nil }
        XCTAssertEqual(model.files.sound(at: first), .playing)
        model.files.close()
        app.accounts.first { $0.id == "a" }?.downloads.drop()
        gives("video/mp4")
        model.files.tap(second)
        try await waitUntil("the film") { model.files.handed != nil }
        XCTAssertNil(model.files.sound(at: first))
        XCTAssertFalse(sound.isPlaying)
    }

    func testWhatIsNoSoundSaysSoAndATapTriesAgain() async throws {
        gives()
        sound.length = nil
        let (model, _) = try await enter(row(1))
        var said: [FileSaid] = []
        model.files.says = { said.append($0) }
        model.files.tap(first)
        try await waitUntil("failed") { model.files.sound(at: first) == .failed }
        XCTAssertEqual(said, [.sentence(L10n.mobile_audio_unplayable)])
        sound.length = 80
        try await plays(first, in: model)
        sound.told(.broken)
        XCTAssertEqual(model.files.sound(at: first), .failed)
        XCTAssertEqual(sound.calls.last, "close")
    }

    /// Whatever a file says of itself.
    func testALengthThatNobodyCanBelieve() async throws {
        gives()
        let (model, _) = try await enter(row(1))
        for length in [0, -5, .infinity, .nan, 1e300] {
            sound.length = length
            try await plays(first, in: model)
            XCTAssertNil(model.files.length(at: first), "\(length)")
            _ = sound.take()
            model.files.seek(at: first, to: 5)
            XCTAssertEqual(sound.take(), [], "there is no place to go to")
            for wild in [Double.nan, .infinity, -3] {
                sound.position = wild
                XCTAssertEqual(model.files.position(at: first), 0)
            }
            app.sounds.stop()
        }
        sound.length = 10
        try await plays(first, in: model)
        sound.position = 50
        XCTAssertEqual(model.files.position(at: first), 10)
        model.files.seek(at: first, to: 99)
        XCTAssertEqual(sound.calls.last, "seek 9.9")
    }

    /// Its message calls it a file: a page has the player, and the sound goes with that.
    func testASoundThatIsCalledAFileHasAPage() async throws {
        gives()
        let (model, _) = try await enter(row(1, media: .other))
        XCTAssertEqual(model.files.tap(first), .download)
        try await waitUntil("it plays") { model.files.sound(at: first) == .playing }
        let handed = try XCTUnwrap(model.files.handed)
        guard case .player = handed.how else { return XCTFail("no player") }
        model.files.playHanded()
        XCTAssertEqual(model.files.sound(at: first), .paused)
        model.files.playHanded()
        XCTAssertEqual(model.files.sound(at: first), .playing)
        model.files.close(handed.number)
        XCTAssertNil(model.files.sound(at: first))
        XCTAssertFalse(sound.isPlaying)
    }

    /// The sender calls it a sound, and it is a list of addresses.
    func testAListIsNeverPlayed() async throws {
        gives("audio/x-mpegurl")
        let (model, _) = try await enter(row(1))
        model.files.tap(first)
        try await waitUntil("the sheet") { model.files.handed != nil }
        guard case .share? = model.files.handed?.how else { return XCTFail("not the sheet") }
        XCTAssertEqual(sound.calls, [])
    }

    func testAFilmThatThePhoneDoesNotPlaySaysSo() async throws {
        gives("video/webm")
        loadedFiles.breaksPDF("/core/file-upload/1/s")
        let (model, _) = try await enter(row(1, media: .video))
        model.files.tap(first)
        try await waitUntil("said") { model.files.handed != nil }
        XCTAssertEqual(model.files.handed?.how, .unreadable)
        XCTAssertEqual(model.files.handed?.words, L10n.mobile_video_unplayable)
    }

    func testAFilmThatBreaksOffSaysSo() async throws {
        gives("video/mp4")
        let (model, _) = try await enter(row(1, media: .video))
        model.files.tap(first)
        try await waitUntil("shown") { model.files.handed != nil }
        let number = try XCTUnwrap(model.files.handed?.number)
        model.files.fails(number + 1)
        XCTAssertNil(model.files.handed?.words)
        model.files.fails(number)
        XCTAssertEqual(model.files.handed?.words, L10n.mobile_video_unplayable)
        XCTAssertNotEqual(model.files.handed?.number, number)
    }

    func testThatAFileLoadsIsToldOnceItTakesLongerThanAMoment() async throws {
        gives(held: true)
        let (model, _) = try await enter(row(1, media: .other), row(2, media: .other))
        var said: [FileSaid] = []
        model.files.says = { said.append($0) }
        model.files.tap(first)
        model.files.tap(second)
        try await waitUntil("it waits") { clock.waits.contains(RoomFiles.quiet) }
        clock.advance(by: RoomFiles.quiet)
        try await waitUntil("told") { !said.isEmpty }
        try await quietWindow(0.05)
        XCTAssertEqual(said, [.loading(.running(done: 0, total: nil))], "of the last one alone")
        model.acts()
        model.files.tap(first)
        XCTAssertEqual(said.last, .sentence(L10n.mobile_error_cancelled))
    }

    func testWhyItDidNotLoadIsToldToWhoWaits() async throws {
        a.onDownload { _ in throw FfiError.NotConnected }
        let (model, _) = try await enter(row(1, media: .other))
        var said: [FileSaid] = []
        model.files.says = { said.append($0) }
        model.files.tap(first)
        try await waitUntil("told") { !said.isEmpty }
        XCTAssertEqual(said, [.sentence(DownloadFailure(FfiError.NotConnected).text)])
    }

    func testTimes() async throws {
        let cases: [(Double, String)] = [
            (0, "0:00"), (5.9, "0:05"), (65, "1:05"), (3723, "1:02:03"), (-1, "0:00"), (.nan, "0:00"),
        ]
        for (seconds, digits) in cases { XCTAssertEqual(SoundTimes.digits(seconds), digits) }
        XCTAssertEqual(SoundTimes.words(65, in: .english), "1 minute, 5 seconds")
        XCTAssertEqual(SoundTimes.shown(5, of: 80).map(Texts.english.resolve), "0:05 of 1:20")
        XCTAssertNil(SoundTimes.shown(5, of: nil))
    }
}
