package android.os

/** The platform's, which Compose calls as it composes: the one of the unit tests' `android.jar` throws. */
@Suppress("unused", "UNUSED_PARAMETER")
object Trace {
    @JvmStatic
    fun beginSection(name: String) = Unit

    @JvmStatic
    fun endSection() = Unit
}
