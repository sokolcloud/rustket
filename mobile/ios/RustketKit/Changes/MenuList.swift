import Observation
import RustketCore

/// The sheet with the menu of a message, from top to bottom. What the person has before their eyes stays where it is:
/// what comes later stands below it.
@MainActor
@Observable
public final class MenuList {
    public enum Section: Equatable, Sendable, Unprinted {
        case quick([QuickReaction])
        case entries([MenuEntry])
        case files([FileChoice])
    }

    public private(set) var sections: [Section]
    /// Something may still come.
    public private(set) var isWaiting: Bool
    /// Why nothing more has come.
    public private(set) var failure: LocalizedText?
    @ObservationIgnored private var isSeen = false
    @ObservationIgnored private var tell: @MainActor (LocalizedText) -> Void = { _ in }

    public init(_ opening: MenuOpening) {
        sections = Self.sections(opening.menu)
        isWaiting = !opening.isWhole
        failure = opening.failure
        guard isWaiting else { return }
        opening.whole { [weak self, weak opening] in self?.take($0, opening?.failure) }
    }

    /// The sheet has arrived: from now on nothing moves. `tell`: why nothing more has come is told by ear, once.
    public func seen(_ tell: @escaping @MainActor (LocalizedText) -> Void = { _ in }) {
        guard !isSeen else { return }
        isSeen = true
        if let failure { tell(failure) } else { self.tell = tell }
    }

    private func take(_ menu: MessageMenu, _ failure: LocalizedText?) {
        isWaiting = false
        self.failure = failure
        if let failure { tell(failure) }
        guard isSeen else {
            sections = Self.sections(menu)
            return
        }
        let there = Set(
            sections.flatMap { section -> [MenuEntry] in
                if case .entries(let entries) = section { entries } else { [] }
            })
        let hasQuick = sections.contains { if case .quick = $0 { true } else { false } }
        for section in Self.sections(menu) {
            switch section {
            case .quick: if !hasQuick { sections.append(section) }
            // The row has said them already.
            case .files: break
            case .entries(let entries):
                let new = entries.filter { !there.contains($0) }
                if !new.isEmpty { sections.append(.entries(new)) }
            }
        }
    }

    private static func sections(_ menu: MessageMenu) -> [Section] {
        (menu.quick.isEmpty ? [] : [.quick(menu.quick)])
            + menu.parts.map { part in
                switch part {
                case .entries(let entries): .entries(entries)
                case .files(let files): .files(files)
                }
            }
    }
}

extension MenuList: CustomReflectable {
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
