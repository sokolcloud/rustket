import Observation
import RustketCore

/// How the encryption of one account stands on the screen, and what the person does about it. A return from the
/// background loads the keys anew, which takes from a moment to many seconds: until it is known how that went, what was
/// shown before stays, and only the buttons rest.
@MainActor
@Observable
public final class EncryptionModel {
    /// The last state that was not `Loading`; `Loading` before the first one.
    private(set) var settled = Encryption.loading
    /// A tap does nothing.
    public private(set) var isResting = true
    /// The core has loaded the keys, or tried them again, for so long that the buttons show it.
    private(set) var isSlow = false
    private(set) var isLaterTapped = false
    private(set) var isRetrying = false
    /// The keys and the password travel without HTTPS.
    public private(set) var isInsecure = false
    /// The page for the password, while it is open.
    public private(set) var page: UnlockModel? {
        didSet { if oldValue !== page { oldValue?.close() } }
    }
    /// The page that shows the password which this phone made, while it is open.
    public internal(set) var saving: SaveModel? {
        didSet { if oldValue !== saving { oldValue?.close() } }
    }
    /// The phone is forgetting that password, also when its page has gone.
    var isSaving = false
    /// The first seconds of that.
    var holdsPage = false
    /// A password is being checked, also when its page has gone.
    public private(set) var isUnlocking = false

    /// A new try of the core's own lasts a few milliseconds, as many a load does: less is not shown.
    static let quiet = Duration.milliseconds(500)
    /// So long the page waits for the state when the call's answer does not tell how it went.
    static let doubt = Duration.seconds(10)

    @ObservationIgnored private let id: String
    @ObservationIgnored let tracker: CallTracker
    @ObservationIgnored let clock: ModelClock
    @ObservationIgnored let log: @Sendable (String) -> Void
    @ObservationIgnored let tell: @MainActor (LocalizedText) -> Void
    /// Reads the core's state, also into this model.
    @ObservationIgnored var readState: @MainActor () -> Void = {}
    /// The rooms are drawn by `now`, and the page may have to go.
    @ObservationIgnored var onChange: @MainActor () -> Void = {}
    /// Nil once closed.
    @ObservationIgnored private(set) var calls: (any AccountCalls)?
    @ObservationIgnored private var state = Encryption.off
    @ObservationIgnored private var slow: Task<Void, Never>?
    @ObservationIgnored private var doubtEnds: Task<Void, Never>?
    /// The answer of the last unlock did not tell how it went: the page waits for the state, or does no longer.
    private enum Doubt { case none, waits, over }
    @ObservationIgnored private var doubt = Doubt.none
    /// Whoever is signed in: an answer for somebody else is none.
    @ObservationIgnored private(set) var session = 0
    @ObservationIgnored private(set) var isInFront = false
    @ObservationIgnored var holdEnds: Task<Void, Never>?
    /// Of the pages of all workspaces: whoever shows them knows them by it.
    private static var pages = 0

    init(
        calls: any AccountCalls, tracker: CallTracker, clock: ModelClock,
        tell: @escaping @MainActor (LocalizedText) -> Void, log: @escaping @Sendable (String) -> Void
    ) {
        (self.calls, self.tracker, self.clock, self.tell, self.log) = (calls, tracker, clock, tell, log)
        id = calls.serverId()
    }

    // What is shown

    /// Of the row in "My account".
    public var words: LocalizedText { EncryptionRules.words(settled) }

    public var banner: EncryptionBanner? {
        var banner = EncryptionRules.banner(settled, laterTapped: isLaterTapped, ourRetry: isRetrying)
        if isSlow { banner?.takesTap = false }
        return banner
    }

    /// The same without what the person has put off: the row in "My account" has its button still.
    public var row: EncryptionBanner? {
        var row = EncryptionRules.banner(settled, laterTapped: false, ourRetry: isRetrying)
        if isSlow { row?.takesTap = false }
        return row
    }

    /// What a button of a room opens; nil: a room has none.
    public var opens: EncryptionPage? { EncryptionRules.opens(settled) }

    /// The page for the password is open, or its rooms may just be opening.
    public var opensRooms: Bool { hasKeys || page != nil || isUnlocking }

    /// The keys are open: what stays closed now waits for something else than the password.
    public var hasKeys: Bool {
        switch settled {
        case .ready, .readOnly, .passphraseToSave: true
        case .off, .loading, .passphraseNeeded, .failed: false
        }
    }

    /// One of its pages lies over the app.
    var hasPage: Bool { page != nil || saving != nil }

    /// Of the page that does.
    var number: Int? { page?.number ?? saving?.number }

    static func newNumber() -> Int {
        pages += 1
        return pages
    }

    /// The core has a password that waits to be saved, and gives it at this moment.
    var canShow: Bool { state == .passphraseToSave }

    /// Such a button is shown as one that takes a tap.
    public var takesTap: Bool { !isSlow }

    var now: KeysNow { KeysNow(settled: settled, isLoading: state == .loading) }

    // What the person does

    /// "Later": until the state is another one.
    public func later() { if opens == .unlock { isLaterTapped = true } }

    /// Once for each tap.
    public func retry() {
        guard case .failed = settled, !isResting, !isRetrying, let calls else { return }
        isRetrying = true
        let session = session
        Task {
            var failure: (any Error)?
            do { try await tracker.run { try await calls.encryptionRetry() } } catch { failure = error }
            if let failure { log("keys not tried again: \(ErrorName.of(failure))") }
            guard self.session == session, self.calls != nil else { return }
            readState()
            isRetrying = false
            guard let failure, case .failed = settled, Self.isWorthTelling(failure) else { return }
            tell(Self.isNotConnected(failure) ? L10n.mobile_admin_not_connected : Sentences.inRoom(failure))
        }
    }

    /// The page for the password; nil: there is nothing to be unlocked now.
    func open() -> UnlockModel? {
        guard calls != nil, opens == .unlock, !isResting, page == nil, saving == nil else { return nil }
        let page = UnlockModel(Self.newNumber(), self, isWrong: settled == .passphraseNeeded(lastWrong: true))
        self.page = page
        return page
    }

    /// What was typed there goes with it; a password that is being checked goes on, and a message tells how it went.
    func closePage() { (page, saving) = (nil, nil) }

    fileprivate func unlock(with password: Secret) {
        guard let calls, !isUnlocking, opens == .unlock, !isResting else { return }
        isUnlocking = true
        let session = session
        Task {
            var failure: (any Error)?
            do { try await tracker.run { try await calls.encryptionUnlock(password) } } catch { failure = error }
            if let failure { log("keys not unlocked: \(ErrorName.of(failure))") }
            guard self.session == session, self.calls != nil else { return }
            readState()
            // That has ended the session too.
            guard self.session == session else { return }
            settle(UnlockEnd.of(failure, state))
        }
    }

    /// Nil: the state does not tell yet.
    private func settle(_ end: UnlockEnd?) {
        guard let end else {
            doubt = .waits
            doubtEnds = Task { [weak self, clock] in
                do { try await clock.wait(clock.now() + Self.doubt) } catch { return }
                guard let self, !Task.isCancelled, doubt == .waits else { return }
                settle(.notConnected)
                doubt = .over
            }
            return
        }
        doubtEnds?.cancel()
        (doubt, isUnlocking, doubtEnds) = (.none, false, nil)
        switch end {
        case .done, .over:
            page = nil
            onChange()
            if let words = end.words { tell(words) }
        // The sign-in is on screen, or comes.
        case .signedOut where page == nil: break
        default:
            if let page { page.ended(end) } else if let words = end.words { tell(words) }
        }
    }

    // What the core says

    func take(_ snapshot: AccountSnapshot) {
        if isInsecure != snapshot.insecure { isInsecure = snapshot.insecure }
        let next = snapshot.encryption
        let old = now
        state = next
        let isResting = next == .loading
        if self.isResting != isResting { self.isResting = isResting }
        if !isResting, settled != next {
            settled = next
            if opens != .unlock { isLaterTapped = false }
        }
        watch()
        if opens != .unlock, !isBroken { page = nil }
        if opens != .save { saving = nil }
        saving?.look()
        if doubt != .none, !isResting { doubtIsOver(next) }
        if now != old { onChange() }
    }

    private func doubtIsOver(_ state: Encryption) {
        let end = UnlockEnd.of(FfiError.NotConnected, state)
        if doubt == .waits { return settle(end) }
        doubt = .none
        // It was said that nothing had changed.
        if end == .done { settle(.done) }
    }

    /// The keys could not be loaded: the page stays with what was typed, and its button is off.
    var isBroken: Bool { if case .failed = settled { true } else { false } }

    /// The time runs anew with each return: what is behind it was not seen.
    func scene(inFront: Bool) {
        guard isInFront != inFront else { return }
        isInFront = inFront
        showsSlow(false)
        watch()
        if !inFront { page?.isHidden() }
        saving?.look()
    }

    private func watch() {
        guard state == .loading, settled != .loading else { return showsSlow(false) }
        guard isInFront else { return stopCounting() }
        guard !isSlow, slow == nil else { return }
        slow = Task { [weak self, clock] in
            do { try await clock.wait(clock.now() + Self.quiet) } catch { return }
            guard let self, !Task.isCancelled else { return }
            showsSlow(true)
        }
    }

    private func showsSlow(_ new: Bool) {
        stopCounting()
        if isSlow != new { isSlow = new }
    }

    private func stopCounting() {
        slow?.cancel()
        slow = nil
    }

    /// Whoever was signed in no longer is.
    func drop() {
        session += 1
        closePage()
        endSaving()
        slow?.cancel()
        doubtEnds?.cancel()
        (slow, doubtEnds, doubt) = (nil, nil, .none)
        (settled, state, isResting) = (.loading, .loading, true)
        (isSlow, isLaterTapped, isRetrying, isUnlocking) = (false, false, false, false)
    }

    func close() {
        drop()
        calls = nil
        (readState, onChange) = ({}, {})
    }

    static func isNotConnected(_ error: any Error) -> Bool {
        (error as? FfiError)?.info().kind == .notConnected
    }

    private static func isWorthTelling(_ error: any Error) -> Bool {
        if case .refused(.encryptionNotWaiting)? = (error as? FfiError)?.info().kind { return false }
        return Sentences.worthTelling(error)
    }
}

extension EncryptionModel: CustomReflectable {
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// How an unlock went. The state decides, not the answer: a session that stops in between answers "not connected"
/// though the keys may have been opened.
enum UnlockEnd: Equatable, Sendable {
    case done
    /// Opened, and switched off since.
    case over
    case wrong
    case notConnected
    case signedOut
    case failed(LocalizedText)

    /// Nil: only the next state tells.
    static func of(_ failure: (any Error)?, _ state: Encryption) -> UnlockEnd? {
        switch state {
        case .ready, .passphraseToSave: return .done
        case .failed(let why, _): return .failed(EncryptionRules.why(why))
        case .off, .readOnly, .passphraseNeeded, .loading: break
        }
        guard let failure else {
            switch state {
            case .loading: return nil
            // Opened, and changed elsewhere since.
            case .passphraseNeeded(let isWrong): return isWrong ? .wrong : .failed(L10n.e2e_err_internal)
            default: return .over
            }
        }
        switch (failure as? FfiError)?.info().kind {
        case .refused(.encryptionPassphraseWrong)?: return .wrong
        case .notConnected?: return state == .loading ? nil : .notConnected
        case .notSignedIn?, .accountStopped?: return .signedOut
        default: return .failed(Sentences.inRoom(failure))
        }
    }

    /// The sentence of the page, or of a message once that has gone.
    var words: LocalizedText? {
        switch self {
        case .done: L10n.e2e_enabled_toast
        // "My account" says how it stands, and over the rooms the banner where messages can still be read.
        case .over: nil
        case .wrong: L10n.e2e_wrong_password
        case .notConnected: L10n.mobile_admin_not_connected
        case .signedOut: L10n.mobile_error_not_signed_in
        case .failed: L10n.e2e_unlock_failed
        }
    }

    var why: LocalizedText? { if case .failed(let why) = self { why } else { nil } }
}

/// The page on which the person enters the encryption password. The typed one stands here and in the call that checks it.
@MainActor
@Observable
public final class UnlockModel: Identifiable {
    /// Under the field.
    public struct Line: Equatable, Sendable, Unprinted {
        /// Another one each time, also with the same words.
        public let number: Int
        public let text: LocalizedText
        public var why: LocalizedText?
        /// What can be done without the password.
        public var hint: LocalizedText?
    }

    /// Another one each time.
    public let number: Int
    /// Whether something is typed; what it is only the field knows, and the call.
    public private(set) var isEmpty = true
    public private(set) var line: Line?
    /// What was typed went while the app was in the background.
    public private(set) var isCleared = false
    /// Grows whenever the field has to be emptied.
    public private(set) var empties = 0

    @ObservationIgnored private var typed = Secret()
    /// Whoever shows the words is drawn anew with each edit.
    private var edits = 0
    @ObservationIgnored private var lines = 0
    /// Nil once closed.
    @ObservationIgnored private weak var keys: EncryptionModel?

    /// In UTF-16 units, as the field counts.
    public static let most = 1024

    fileprivate init(_ number: Int, _ keys: EncryptionModel, isWrong: Bool) {
        self.number = number
        self.keys = keys
        if isWrong { say(.wrong) }
    }

    /// What is typed, for the one view that shows it.
    public var secret: Secret {
        _ = edits
        return typed
    }

    /// A password is being checked: the field takes nothing.
    public var isBusy: Bool { keys?.isUnlocking == true }

    /// The words beside the button, while it is off for a reason that is not to be seen; nil: there is none.
    public var waits: LocalizedText? {
        guard let keys, !isBusy else { return nil }
        if let banner = keys.banner, keys.isBroken { return banner.text }
        return keys.isSlow ? EncryptionRules.words(.loading) : nil
    }

    /// The keys could not be loaded: why, unless `line` says it already.
    public var whyWaits: LocalizedText? {
        guard let keys, keys.isBroken, !isBusy, let why = keys.banner?.detail, why != line?.why else { return nil }
        return why
    }

    public var isInsecure: Bool { keys?.isInsecure == true }

    /// A drag may take the page away: nothing that was typed goes with it. What is being checked goes on without it.
    public var mayGo: Bool { isEmpty || isBusy }

    /// "Enable encryption" is shown as one that takes a tap.
    public var takesTap: Bool { !isEmpty && !isBusy && keys?.opens == .unlock && keys?.takesTap == true }

    /// The field after each edit.
    public func edit(_ new: Secret) {
        guard keys != nil, !isBusy else { return }
        typed = new
        edits += 1
        if isEmpty != new.isEmpty { isEmpty = new.isEmpty }
        if !new.isEmpty, isCleared { isCleared = false }
    }

    public func unlock() {
        guard let keys, takesTap, !keys.isResting else { return }
        line = nil
        isCleared = false
        keys.unlock(with: typed)
    }

    fileprivate func ended(_ end: UnlockEnd) {
        if end == .wrong { empty() }
        say(end)
    }

    private func say(_ end: UnlockEnd) {
        guard let words = end.words else { return }
        lines += 1
        line = Line(
            number: lines, text: words, why: end.why, hint: end == .wrong ? L10n.mobile_e2e_lost_password_hint : nil)
    }

    /// The app is in the background, and what was typed is not kept for whoever opens it next.
    fileprivate func isHidden() {
        guard !isEmpty else { return }
        empty()
        isCleared = true
    }

    private func empty() {
        typed = Secret()
        edits += 1
        isEmpty = true
        empties += 1
    }

    fileprivate func close() {
        empty()
        keys = nil
    }
}

extension UnlockModel: CustomReflectable {
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
