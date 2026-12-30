import RustketCore

/// One way to a message of an open room: where it is, then the pages up to it. It moves nothing itself.
@MainActor
final class MessageSeek {
    enum End: Equatable, Sendable, Unprinted {
        /// Its row is in the timeline since then.
        case shown(epoch: UInt64, version: UInt64)
        /// It is a reply in a thread, which a room's pages need not have, or of the room and not of this thread.
        case elsewhere(FoundElsewhere)
        /// Nil: nothing is to be said.
        case none(LocalizedText?)
        /// A page failed, which the timeline shows too.
        case noPage(LocalizedText?)
    }

    /// Read off the main actor, since a snapshot copies every row.
    private struct Answer: Sendable, Unprinted {
        let reveal: Result<Reveal, FfiError>
        let epoch, version: UInt64
        let hasFailedPage: Bool
    }

    private let calls: any RoomCalls
    private let clock: ModelClock
    private let tracker: CallTracker
    private let log: @Sendable (String) -> Void
    private var ended: (@MainActor (End) -> Void)?
    /// Before pages are asked for again that the server refused as too many at once.
    private var rest: Task<Void, Never>?

    /// `ended` is called once, never after `cancel()`.
    init(
        calls: any RoomCalls, clock: ModelClock, tracker: CallTracker, log: @escaping @Sendable (String) -> Void,
        ended: @escaping @MainActor (End) -> Void
    ) {
        self.calls = calls
        self.clock = clock
        self.tracker = tracker
        self.log = log
        self.ended = ended
    }

    /// `isQuote`: it is asked for by a quote, which may be of any room. `atMs`: it is known to be on this page, and when
    /// it was sent.
    func start(_ message: String, isQuote: Bool, atMs: Int64? = nil) {
        Task {
            // The core cannot be stopped, but an older one must not take the place of a newer one there.
            guard ended != nil else { return }
            if let atMs { return await load(message, atMs: atMs) }
            let place: MessagePlace
            do {
                place = try await tracker.run { [calls] in try await calls.locate(message) }
            } catch {
                return failed("message not located", error, SeekRules.sentence(unlocated: error, isQuote: isQuote))
            }
            let thread = calls.tmid()
            // The first message of a thread is of the room, and shown here too.
            guard place.threadId == thread || place.threadId == nil && message == thread else {
                return end(.elsewhere(FoundElsewhere(message: message, atMs: place.tsMs, thread: place.threadId)))
            }
            await load(message, atMs: place.tsMs)
        }
    }

    private func load(_ message: String, atMs: Int64) async {
        for waits in 0...JumpRules.mostWaits {
            guard ended != nil else { return }
            let answer = await reveal(message, atMs: atMs)
            switch answer.reveal {
            case .success(let reveal): return end(SeekRules.end(reveal, epoch: answer.epoch, version: answer.version))
            case .failure(let error):
                if waits < JumpRules.mostWaits, case .rateLimited(let retryAfterMs) = error.info().kind {
                    await wait(JumpRules.rest(retryAfterMs))
                } else {
                    let sentence = SeekRules.sentence(unrevealed: error)
                    return failed("message not loaded", error, sentence, isPage: answer.hasFailedPage)
                }
            }
        }
    }

    private func reveal(_ message: String, atMs: Int64) async -> Answer {
        let answer = try? await tracker.run { [calls] in
            var reveal: Result<Reveal, FfiError>
            do {
                reveal = .success(try await calls.reveal(message, atMs: atMs))
            } catch {
                reveal = .failure(error as? FfiError ?? .Internal(reason: ""))
            }
            let now = calls.snapshot()
            return Answer(
                reveal: reveal, epoch: now.epoch, version: now.version, hasFailedPage: now.historyError != nil)
        }
        return answer ?? Answer(reveal: .failure(.Cancelled), epoch: 0, version: 0, hasFailedPage: false)
    }

    func cancel() {
        ended = nil
        rest?.cancel()
    }

    private func wait(_ time: Duration) async {
        // It may have been given up while the core was asked.
        guard ended != nil else { return }
        let until = clock.now() + time
        let rest = Task { [clock] in
            do { try await clock.wait(until) } catch { return }
        }
        self.rest = rest
        await rest.value
    }

    private func failed(_ what: String, _ error: any Error, _ sentence: LocalizedText?, isPage: Bool = false) {
        if ended != nil { log("\(what): \(ErrorName.of(error))") }
        end(isPage ? .noPage(sentence) : .none(sentence))
    }

    private func end(_ end: End) {
        let ended = ended
        self.ended = nil
        ended?(end)
    }
}

extension MessageSeek: CustomReflectable {
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// What is said when a message is not reached.
enum SeekRules {
    static func end(_ reveal: Reveal, epoch: UInt64, version: UInt64) -> MessageSeek.End {
        switch reveal {
        case .shown: .shown(epoch: epoch, version: version)
        case .notLoaded: .none(L10n.room_timeline_jump_not_loaded)
        case .gone: .none(L10n.mobile_show_gone)
        }
    }

    static func sentence(unlocated error: any Error, isQuote: Bool) -> LocalizedText? {
        switch (error as? FfiError)?.info().kind {
        case .refused(.messageGone): isQuote ? L10n.mobile_show_quote_not_found : L10n.mobile_show_not_found
        // The room has ended, which is said elsewhere.
        case .cancelled, .unknownRoom: nil
        default: told(error)
        }
    }

    static func sentence(unrevealed error: any Error) -> LocalizedText? {
        switch (error as? FfiError)?.info().kind {
        // Also of an app that went to the background on the way.
        case .cancelled, .unknownRoom, .notConnected: nil
        default: told(error)
        }
    }

    private static func told(_ error: any Error) -> LocalizedText? {
        Sentences.worthTelling(error) ? Sentences.inRoom(error) : nil
    }
}
