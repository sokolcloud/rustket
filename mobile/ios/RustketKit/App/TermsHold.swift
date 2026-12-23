/// Whether the way back to the foreground resumes the core while the terms may be pending:
/// `inFront` says whether the app is in front, `held` whether its move there resumed nothing
/// because the terms were pending.
struct TermsHold: Equatable, Sendable {
    let inFront: Bool
    let held: Bool

    init(inFront: Bool = false, held: Bool = false) {
        self.inFront = inFront
        self.held = held
    }

    /// The app came to the front: resumes unless the terms are pending, which holds it.
    func foreground(pending: Bool) -> (TermsHold, resumes: Bool) {
        (TermsHold(inFront: true, held: pending), resumes: TermsRules.resumes(pending: pending))
    }

    /// The app left the front: nothing is held any more.
    func background() -> TermsHold { TermsHold() }

    /// The terms were accepted: resumes only a move they held back, once.
    func accepted(pending: Bool) -> (TermsHold, resumes: Bool) {
        guard inFront, held, TermsRules.resumes(pending: pending) else { return (self, resumes: false) }
        return (TermsHold(inFront: true, held: false), resumes: true)
    }
}

/// The app's gate of the terms of use. The facade refuses nothing by itself: while they are
/// pending the core stays suspended, and what comes from outside the app is dropped, not kept.
enum TermsRules {
    /// Whether the move to the front, or an acceptance, may resume the core.
    static func resumes(pending: Bool) -> Bool { !pending }

    /// Whether something from outside the app (a link, a notification's tap) may reach the facade.
    static func takesFromOutside(pending: Bool) -> Bool { !pending }
}
