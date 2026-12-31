import AVFoundation
import RustketKit
import XCTest

@testable import RustketApp

/// What the phone does with a file that takes it for ever, and with its own sound.
@MainActor
final class PhoneSoundTests: XCTestCase {
    /// Reads a sound only once it is let go.
    private final class Slow: @unchecked Sendable {
        private let lock = NSLock()
        private var (count, ended, inTask) = (0, 0, false)
        private let door = DispatchSemaphore(value: 0)

        var begun: Int { lock.withLock { count } }
        var done: Int { lock.withLock { ended } }
        /// One of them took a thread that the app's tasks share.
        var wasInTask: Bool { lock.withLock { inTask } }

        func open(_ times: Int = 1) { for _ in 0..<times { door.signal() } }

        func read(_ path: String, _ type: String?) throws -> PhoneSound.Read {
            let isTask = withUnsafeCurrentTask { $0 != nil }
            lock.withLock { (count, inTask) = (count + 1, inTask || isTask) }
            door.wait()
            defer { lock.withLock { ended += 1 } }
            return try PhoneSound.Read(path, type)
        }
    }

    private var file: URL!
    private let slow = Slow()
    private var sound: PhoneSound!
    private var asked: [String] = []
    private let setActive = PhoneAudio.setActive

    override func setUp() async throws {
        file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileTestCase.wav(2).write(to: file)
    }

    override func tearDown() async throws {
        PhoneAudio.setActive = setActive
        sound?.close()
        slow.open(20)
        try? FileManager.default.removeItem(at: file)
        XCTAssertFalse(PhoneAudio.isTaken)
    }

    private func make(_ patience: Duration) -> PhoneSound {
        let sound = PhoneSound(patience: patience) { [slow] in try slow.read($0, $1) }
        self.sound = sound
        return sound
    }

    private func opens(_ sound: PhoneSound) async -> Bool {
        (try? await sound.open(file.path, type: "audio/wav")) != nil
    }

    func testOneThatIsReadForEverIsGivenUpAndTwoAtMostAreLost() async throws {
        let sound = make(.milliseconds(200))
        for _ in 0..<4 {
            let start = ContinuousClock.now
            var isOpen: Bool?
            Task { isOpen = await self.opens(sound) }
            try await waitUntil("given up") { isOpen != nil }
            XCTAssertEqual(isOpen, false)
            XCTAssertGreaterThanOrEqual(start.duration(to: .now), .milliseconds(190))
        }
        XCTAssertEqual(slow.begun, 2)
        XCTAssertFalse(slow.wasInTask, "the app's other tasks go on")
        slow.open(2)
        try await waitUntil("both have ended") { self.slow.done == 2 }
        XCTAssertFalse(sound.play(), "what comes too late is not taken")
        slow.open()
        let isOpen = await opens(sound)
        XCTAssertTrue(isOpen, "a good one is read again")
    }

    /// The next one waits for its turn while the earlier ones are still read.
    func testAQuickHandLosesNoGoodSound() async throws {
        let sound = make(.seconds(10))
        for number in 1...2 {
            Task { await self.opens(sound) }
            try await waitUntil("read") { self.slow.begun == number }
            sound.close()
        }
        let last = Task { await self.opens(sound) }
        try await Task.sleep(for: .milliseconds(150))
        XCTAssertEqual(slow.begun, 2)
        slow.open(3)
        let isOpen = await last.value
        XCTAssertTrue(isOpen)
        XCTAssertEqual(sound.position, 0)
        PhoneAudio.setActive = { _, _ in }
        XCTAssertTrue(sound.play())
    }

    func testOneThatIsStoppedMeanwhileStaysStopped() async throws {
        let sound = make(.seconds(10))
        let first = Task { await self.opens(sound) }
        try await waitUntil("read") { self.slow.begun == 1 }
        sound.close()
        slow.open()
        let isOpen = await first.value
        XCTAssertFalse(isOpen)
        XCTAssertFalse(sound.play(), "nothing is there")
        XCTAssertFalse(PhoneAudio.isTaken)
    }

    func testTheSystemIsNotAskedForOneOfTooManyFragments() async throws {
        let box = Data([0, 0, 0, 8]) + Data("moof".utf8)
        var all = Data()
        for _ in 0...8192 { all.append(box) }
        try all.write(to: file)
        slow.open()
        let isOpen = await opens(make(.seconds(10)))
        XCTAssertFalse(isOpen)
        XCTAssertEqual(slow.begun, 0)
    }

    // The phone's own sound

    private func listen() {
        PhoneAudio.setActive = { [weak self] isOn, options in
            self?.asked.append("\(isOn) \(options == .notifyOthersOnDeactivation)")
        }
    }

    func testThePhonesSoundIsTakenAndGivenBackWithAWordToTheOthers() async throws {
        listen()
        let sound = PhoneSound()
        _ = try await sound.open(file.path, type: "audio/wav")
        XCTAssertEqual(asked, [])
        XCTAssertTrue(sound.play())
        XCTAssertEqual(asked, ["true false"])
        sound.pause()
        XCTAssertTrue(sound.play())
        XCTAssertEqual(asked.count, 1, "a pause of the person keeps it")
        sound.rest()
        sound.rest()
        sound.close()
        XCTAssertEqual(asked, ["true false", "false true"])
    }

    func testWhatThePhoneTells() async throws {
        listen()
        let sound = PhoneSound()
        var told: [SoundEvent] = []
        sound.told = { told.append($0) }
        _ = try await sound.open(file.path, type: "audio/wav")
        let (center, session) = (NotificationCenter.default, AVAudioSession.sharedInstance())
        func turns(_ why: AVAudioSession.RouteChangeReason) {
            center.post(
                name: AVAudioSession.routeChangeNotification, object: session,
                userInfo: [AVAudioSessionRouteChangeReasonKey: why.rawValue])
        }
        turns(.newDeviceAvailable)
        turns(.categoryChange)
        turns(.oldDeviceUnavailable)
        try await waitUntil("told") { !told.isEmpty }
        XCTAssertEqual(told, [.held], "headphones that are plugged in hold nothing")
        center.post(name: AVAudioSession.mediaServicesWereResetNotification, object: session)
        try await waitUntil("told") { told.count > 1 }
        XCTAssertEqual(told, [.held, .broken])
        sound.close()
    }
}
