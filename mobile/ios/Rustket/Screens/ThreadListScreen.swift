import RustketCore
import RustketKit
import SwiftUI

/// The threads of a room.
struct ThreadListScreen: View {
    @Environment(\.texts) private var texts

    var body: some View {
        Color(.systemBackground)
            .navigationTitle(Text(verbatim: texts.resolve(L10n.room_header_threads)))
            .navigationBarTitleDisplayMode(.inline)
    }
}
