package io.github.sokolcloud.rustket.app

/**
 * The line that names this build, for a tester's report (not localised): `Rustket <version>
 * (<first 7 digits of the commit>)`, or `Rustket <version>` when the build has no revision
 * (`BuildConfig.GIT_REVISION` empty, a local build) or the revision is not a commit id.
 */
object BuildLine {
    private val REVISION = Regex("^[0-9a-f]{40}$")

    fun text(versionName: String, revision: String): String =
        if (REVISION.matches(revision)) "Rustket $versionName (${revision.take(7)})" else "Rustket $versionName"
}
