import RustketCore
import RustketKit
import SwiftUI

/// Stands where a room's messages will be, and says that they cannot be shown yet.
struct RoomPlaceScreen: View, Unprinted {
    let account: AccountModel
    let rid: String

    @Environment(\.texts) private var texts

    var body: some View {
        ScreenColumn(underBar: true) {
            switch account.rooms.place(rid) {
            case .shown(let row):
                let look = RowRules.look(row, presence: false)
                let marks = [RowRules.kindText(look.kind)] + look.marks.map(RowRules.markText)
                VStack(alignment: .leading, spacing: 12) {
                    RoomName(name: row.name, look: look, lines: nil, font: .title2)
                        .accessibilityElement(children: .ignore)
                        .accessibilityLabel(Text(verbatim: row.name))
                        .accessibilityValue(Text(verbatim: marks.map(texts.resolve).joined(separator: ", ")))
                        .accessibilityAddTraits(.isHeader)
                        .accessibilityIdentifier("place.title")
                    Text(verbatim: texts.resolve(L10n.mobile_room_not_yet))
                        .accessibilityIdentifier("place.text")
                }
                .navigationTitle(Text(verbatim: row.name))
            case .waiting:
                BusyLine(sentence: L10n.app_loading_rooms)
            case .gone:
                // The model takes the page back.
                EmptyView()
            }
        }
        .navigationBarTitleDisplayMode(.inline)
    }
}
