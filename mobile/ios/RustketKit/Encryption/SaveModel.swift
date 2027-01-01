import Observation
import RustketCore

/// The page that shows the password which this phone made for the keys, until the person has saved it. The words stand
/// here and nowhere else, and only while the page is before the person's eyes: each return asks the core for them anew.
@MainActor
@Observable
public final class SaveModel: Identifiable {
    /// A call that went wrong.
    public struct Failure: Equatable, Sendable, Unprinted {
        /// Another one each time, also with the same words.
        public let number: Int
        public let text: LocalizedText
        public let why: LocalizedText
    }

    /// Another one each time.
    public let number: Int
    /// The words; nil: they are away, or not there yet.
    public private(set) var secret: Secret?
    /// They could not be read.
    public private(set) var unread: Failure?
    /// The phone could not forget them: they are not saved as far as it knows.
    public private(set) var unsaved: Failure?
    /// They have been away for so long that the page shows it.
    private var isSlow = false
    /// "Have you saved it?": another number each time. Nil: that is not asked.
    public private(set) var asks: Int?
    /// The screen is recorded or shared, and the page does not show them.
    public private(set) var isHidden = false
    /// The person has had them before their eyes on this page, or has copied them.
    private var isKnown = false
    /// How often they were copied; each time it is told.
    public private(set) var copies = 0
    /// It stands on the page that they were.
    public private(set) var isCopied = false
    /// How often the person has taken a picture of them.
    public private(set) var pictures = 0

    /// A copy leaves the clipboard after it.
    public static let copyLasts = Duration.seconds(600)
    /// Less is not shown: a return takes a few milliseconds.
    static let quiet = EncryptionModel.quiet

    /// Nil once closed.
    @ObservationIgnored private weak var keys: EncryptionModel?
    @ObservationIgnored private let clock: ModelClock
    @ObservationIgnored private let read: @MainActor () async throws -> Secret
    /// The page is on the screen of an active scene.
    @ObservationIgnored private var isSeen = false
    /// The question to the core that counts; the answers to all others are thrown away.
    @ObservationIgnored private var question: Int?
    @ObservationIgnored private var questions = 0
    @ObservationIgnored private var failures = 0
    @ObservationIgnored private var asked = 0
    @ObservationIgnored private var slow: Task<Void, Never>?
    @ObservationIgnored private var copyEnds: Task<Void, Never>?

    init(
        _ number: Int, _ keys: EncryptionModel, clock: ModelClock, read: @escaping @MainActor () async throws -> Secret
    ) {
        (self.number, self.keys, self.clock, self.read) = (number, keys, clock, read)
    }

    /// The phone is forgetting them.
    public var isBusy: Bool { keys?.isSaving == true }

    /// "Later" works: for a while after "I saved my password" the page waits for the answer.
    public var mayClose: Bool { keys?.holdsPage != true }

    /// "Copy" is shown as what takes a tap.
    public var takesTap: Bool { !isBusy && unread == nil && !isSlow }

    /// So is "I saved my password". Nobody has saved what was never to be seen.
    public var takesSaved: Bool { takesTap && isKnown && !isHidden }

    public var isAsked: Bool { asks != nil }

    /// The words beside the empty box, once that lasts.
    public var waits: LocalizedText? { isSlow && !isBusy ? EncryptionRules.words(.loading) : nil }

    /// Of the scene that the page stands in.
    public func seen(_ isSeen: Bool) {
        self.isSeen = isSeen
        look()
    }

    /// After every change of what the words depend on.
    func look() {
        guard isSeen, keys?.maySave == true else {
            drop()
            return watch()
        }
        if secret == nil, question == nil, unread == nil, !isBusy { ask() }
        watch()
    }

    private func drop() {
        question = nil
        if secret != nil { secret = nil }
        if unread != nil { unread = nil }
        cancel()
        endCopied()
    }

    private func ask() {
        questions += 1
        let number = questions
        question = number
        Task { [weak self, read] in
            let answer: Result<Secret, any Error>
            do { answer = .success(try await read()) } catch { answer = .failure(error) }
            self?.answered(answer, to: number)
        }
    }

    private func answered(_ answer: Result<Secret, any Error>, to number: Int) {
        guard question == number, let keys else { return }
        if case .failure(let error) = answer { keys.note("encryption password not read", error) }
        // The state may be another one by now, and the answer is of no use then.
        keys.readState()
        guard question == number else { return }
        question = nil
        switch answer {
        case .success(let words) where !words.isEmpty: secret = words
        case .success: unread = failure(L10n.mobile_e2e_show_failed, L10n.e2e_err_internal)
        case .failure(let error): unread = failure(L10n.mobile_e2e_show_failed, EncryptionModel.why(error))
        }
        watch()
    }

    private func failure(_ text: LocalizedText, _ why: LocalizedText) -> Failure {
        failures += 1
        return Failure(number: failures, text: text, why: why)
    }

    /// "Retry" after they could not be read.
    public func readAgain() {
        guard unread != nil else { return }
        unread = nil
        look()
    }

    /// The words, for the clipboard. Nil: there are none to be copied.
    public func copy() -> Secret? {
        guard let secret, !isBusy else { return nil }
        copies += 1
        isCopied = true
        isKnown = true
        copyEnds?.cancel()
        copyEnds = Task { [weak self, clock] in
            do { try await clock.wait(clock.now() + Self.copyLasts) } catch { return }
            if !Task.isCancelled { self?.endCopied() }
        }
        return secret
    }

    /// Nobody is told later that the copy is still there.
    private func endCopied() {
        copyEnds?.cancel()
        copyEnds = nil
        if isCopied { isCopied = false }
    }

    /// The words are on the screen, not scrolled away.
    public func inSight() { if secret != nil, !isHidden, !isKnown { isKnown = true } }

    /// Whether the page shows a sentence in place of the words.
    public func hides(_ isHidden: Bool) {
        if self.isHidden != isHidden { self.isHidden = isHidden }
        if isHidden { cancel() }
    }

    /// The person has taken a picture of the screen with the words on it.
    public func pictured() { if secret != nil { pictures += 1 } }

    /// "I saved my password", or "Retry" after that went wrong: then the person has said yes before.
    public func saved() {
        guard secret != nil, !isBusy, !isAsked, isKnown, !isHidden else { return }
        guard unsaved == nil else { return save() }
        asked += 1
        asks = asked
    }

    /// The answer to this question.
    public func answer(_ number: Int, yes: Bool) {
        guard asks == number else { return }
        asks = nil
        if yes { save() }
    }

    private func cancel() { if isAsked { asks = nil } }

    private func save() { if keys?.save() == true { unsaved = nil } }

    func failed(_ error: any Error) {
        unsaved = failure(L10n.e2e_save_failed, EncryptionModel.why(error))
        look()
    }

    private func watch() {
        guard isSeen, secret == nil, unread == nil, keys?.isInFront == true else {
            slow?.cancel()
            slow = nil
            if isSlow { isSlow = false }
            return
        }
        guard !isSlow, slow == nil else { return }
        slow = Task { [weak self, clock] in
            do { try await clock.wait(clock.now() + Self.quiet) } catch { return }
            if !Task.isCancelled { self?.isSlow = true }
        }
    }

    func close() {
        isSeen = false
        drop()
        watch()
        keys = nil
    }
}

extension SaveModel: CustomReflectable {
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

extension EncryptionModel {
    /// So long "Later" waits for the answer to "I saved my password".
    static let hold = Duration.seconds(10)

    /// The password that this phone made can be shown just now.
    var maySave: Bool { isInFront && canShow }

    /// The page that shows it; nil: none waits to be saved. `atRest`: also while the keys are loaded, and its box is empty
    /// until they are.
    func openSaving(atRest: Bool = false) -> SaveModel? {
        guard let calls, opens == .save, atRest || !isResting, page == nil, saving == nil else { return nil }
        let page = SaveModel(Self.newNumber(), self, clock: clock) { [tracker] in
            try await tracker.run { try await calls.encryptionPassphrase() }
        }
        saving = page
        return page
    }

    /// Once at a time. The core brings it to its end whatever becomes of the page.
    fileprivate func save() -> Bool {
        guard let calls, !isSaving, canShow else { return false }
        (isSaving, holdsPage) = (true, true)
        holdEnds = Task { [weak self, clock] in
            do { try await clock.wait(clock.now() + Self.hold) } catch { return }
            if !Task.isCancelled { self?.holdsPage = false }
        }
        let session = session
        Task {
            var failure: (any Error)?
            do { try await tracker.run { try await calls.encryptionPassphraseSaved() } } catch { failure = error }
            if let failure { note("encryption password not forgotten", failure) }
            guard self.session == session, self.calls != nil else { return }
            readState()
            guard self.session == session else { return }
            endSaving()
            saved(failure)
        }
        return true
    }

    private func saved(_ failure: (any Error)?) {
        guard let failure, settled == .passphraseToSave else {
            // Nothing is left to be shown, also while the keys are loaded just now.
            saving = nil
            onChange()
            // Not when it was switched off in that moment.
            if failure == nil, settled == .ready || settled == .passphraseToSave { tell(L10n.e2e_enabled_toast) }
            return
        }
        switch (failure as? FfiError)?.info().kind {
        // The sign-in is on screen, or comes.
        case .notSignedIn?, .accountStopped?: break
        default: if let saving { saving.failed(failure) } else { tell(L10n.e2e_save_failed) }
        }
    }

    func endSaving() {
        holdEnds?.cancel()
        holdEnds = nil
        if isSaving { isSaving = false }
        if holdsPage { holdsPage = false }
    }

    static func why(_ error: any Error) -> LocalizedText {
        isNotConnected(error) ? L10n.mobile_admin_not_connected : Sentences.inRoom(error)
    }

    func note(_ what: String, _ error: any Error) { log("\(what): \(ErrorName.of(error))") }
}
