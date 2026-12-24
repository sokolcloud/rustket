import RustketCore
import RustketKit
import SwiftUI

/// The system's search field for the rooms of the list.
struct RoomSearch: ViewModifier, Unprinted {
    let rooms: RoomListModel
    /// A page or a sheet lies over the list. It may end the search for the system: it goes on, with the same
    /// text, when the list is back.
    let isCovered: @MainActor () -> Bool

    @Environment(\.texts) private var texts
    @Environment(\.scenePhase) private var phase
    @State private var field = SearchField()

    /// Nothing covers the list, and the app neither.
    private var isInFront: Bool { !isCovered() && phase == .active }

    func body(content: Content) -> some View {
        content
            .background { FieldWatch(field: field, rooms: rooms).accessibilityHidden(true) }
            .searchable(
                text: Binding(get: { rooms.searchText ?? "" }, set: { rooms.type($0) }),
                isPresented: Binding(
                    get: { rooms.searchText != nil },
                    set: { isPresented in
                        if !isPresented {
                            if isInFront { rooms.closeSearch() }
                        } else if !isCovered() {
                            rooms.openSearch()
                        } else {
                            // SwiftUI does not ask again whether it is open. Not from within the opening.
                            Task { field.follow(rooms) }
                        }
                    }),
                prompt: Text(verbatim: texts.resolve(L10n.sidebar_search))
            )
            .modifier(BarStays())
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
            // Once for each text; what comes while something covers the list is not said later.
            .onChange(of: rooms.outcome) { _, outcome in
                if let outcome, isInFront { Say.sentence(outcome.text, in: texts) }
            }
    }
}

/// The field as UIKit has it. When a search ends in the moment in which a page comes over the list, as by a
/// link, UIKit can miss it: the field stays open under the page, takes the keyboard at the return, and SwiftUI
/// tells that as if a person had opened a search.
@MainActor
private final class SearchField {
    weak var watch: UIViewController?

    /// Closes a field that is open without a search.
    func follow(_ rooms: RoomListModel) {
        guard rooms.searchText == nil,
            let search = sequence(first: watch, next: { $0?.parent }).lazy
                .compactMap({ $0?.navigationItem.searchController }).first, search.isActive
        else { return }
        search.isActive = false
    }
}

/// Looks after the field when a page has covered the list, and before the list is back.
private struct FieldWatch: UIViewControllerRepresentable {
    let field: SearchField
    let rooms: RoomListModel

    final class Controller: UIViewController {
        var follow: () -> Void = {}

        override func viewWillAppear(_ animated: Bool) {
            super.viewWillAppear(animated)
            follow()
        }

        override func viewDidDisappear(_ animated: Bool) {
            super.viewDidDisappear(animated)
            follow()
        }
    }

    func makeUIViewController(context: Context) -> Controller {
        let controller = Controller()
        controller.view.isUserInteractionEnabled = false
        field.watch = controller
        return controller
    }

    func updateUIViewController(_ controller: Controller, context: Context) {
        controller.follow = { [field, rooms] in field.follow(rooms) }
    }
}

/// The search would take the bar away, and with it the workspaces and "Room list display". On a turned phone
/// it may: between the bar and the keyboard not one row would be seen.
private struct BarStays: ViewModifier {
    @Environment(\.verticalSizeClass) private var height

    func body(content: Content) -> some View {
        if #available(iOS 17.1, *) {
            content.searchPresentationToolbarBehavior(height == .compact ? .automatic : .avoidHidingContent)
        } else {
            content
        }
    }
}
