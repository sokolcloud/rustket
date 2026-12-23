import RustketCore
import SwiftUI

/// Stands where the login and the rooms will be: which workspace is there.
struct WorkspaceScreen: View {
    let title: TextLabel?
    let address: String?

    var body: some View {
        ScreenColumn {
            VStack(alignment: .leading, spacing: 8) {
                ScreenTitle(title: title)
                    .accessibilityIdentifier("workspace.name")
                if let address {
                    AddressText(address: address)
                        .foregroundStyle(Color(.secondaryText))
                        .accessibilityIdentifier("workspace.address")
                }
            }
        }
    }
}
