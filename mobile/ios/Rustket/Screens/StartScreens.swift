import RustketCore
import RustketKit
import SwiftUI

struct StartingScreen: View {
    let title: TextLabel?

    var body: some View {
        VStack(spacing: 16) {
            ProgressView()
                .controlSize(.large)
                .accessibilityHidden(true)
            ScreenTitle(title: title, font: .body)
                .accessibilityIdentifier("starting.title")
        }
        .padding()
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

/// The core could not be made or did not start; the sentence is the title.
struct StartFailedScreen: View {
    let title: TextLabel?
    let retry: () -> Void

    var body: some View {
        ScreenColumn {
            ScreenTitle(title: title, font: .title3)
                .accessibilityIdentifier("startFailed.title")
            SubmitButton(label: L10n.login_retry, action: retry)
                .accessibilityIdentifier("startFailed.retry")
        }
    }
}
