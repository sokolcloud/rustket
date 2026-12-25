package io.github.sokolcloud.rustket.age

import android.app.Activity
import com.google.android.play.agesignals.AgeSignalsAccessResult
import com.google.android.play.agesignals.AgeSignalsException
import com.google.android.play.agesignals.AgeSignalsResult
import com.google.android.play.agesignals.ApplicableAgeFeaturesResult
import com.google.android.play.agesignals.model.AgeSignalsErrorCode
import com.google.android.play.agesignals.model.AgeSignalsStatus
import com.google.android.play.agesignals.model.ApplicableAgeFeature
import com.google.android.play.agesignals.testing.FakeAgeSignalsManager
import io.github.sokolcloud.rustket.app.AgeAccess
import io.github.sokolcloud.rustket.app.AgeFailure
import io.github.sokolcloud.rustket.expectThrows
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The library's own answers and errors in the app's words, with the library's own fake. */
class PlayAgeTest {
    private val manager = FakeAgeSignalsManager()

    /** The request holds an activity and the fake never uses it. */
    private var activity: Activity? = makeActivity()

    private fun age(installer: String? = "com.android.vending") = PlayAge({ installer }, { activity }, { manager })

    private fun makeActivity(): Activity {
        val unsafe = Class.forName("sun.misc.Unsafe").getDeclaredField("theUnsafe").apply { isAccessible = true }.get(null) as sun.misc.Unsafe
        return unsafe.allocateInstance(Activity::class.java) as Activity
    }

    @Test
    fun onlyTheStoresInstallationIsAsked() {
        assertTrue(age().fromStore())
        for (other in listOf(null, "", "com.google.android.packageinstaller", "org.fdroid.fdroid")) assertFalse("$other", age(other).fromStore())
    }

    @Test
    fun theLibraryIsMadeOnlyByACall() {
        var made = 0
        val age = PlayAge({ null }, { null }) { manager.also { made++ } }
        age.fromStore()
        assertEquals(0, made)
    }

    @Test
    fun mandatoryOnlyWhenTheStoreNamesIt() = runBlocking {
        manager.setNextApplicableAgeFeaturesResult(ApplicableAgeFeaturesResult.builder().setFeatures(setOf(ApplicableAgeFeature.MANDATORY_SHARING)).build())
        assertTrue(age().mandatory())
        manager.setNextApplicableAgeFeaturesResult(ApplicableAgeFeaturesResult.builder().setFeatures(emptySet()).build())
        assertFalse(age().mandatory())
    }

    @Test
    fun theAnswerToTheRequest() = runBlocking {
        val expected = mapOf(
            AgeSignalsStatus.UNSPECIFIED to AgeAccess.OTHER,
            AgeSignalsStatus.SHARED to AgeAccess.SHARED,
            AgeSignalsStatus.NOT_SHARED to AgeAccess.OTHER,
            AgeSignalsStatus.VERIFICATION_REQUIRED to AgeAccess.VERIFICATION_REQUIRED,
        )
        for ((status, access) in expected) {
            manager.setNextAgeSignalsAccessResult(AgeSignalsAccessResult.builder().setAgeSignalsStatus(status).build())
            assertTrue("$status", age().access() === access)
        }
    }

    @Test
    fun withoutAnActivityTheRequestFailsAndMayBeMadeAgain() = runBlocking {
        activity = null
        assertTrue(expectThrows<AgeFailure>("no activity") { age().access() }.retryable)
    }

    @Test
    fun theUpperEndOfTheRange() = runBlocking {
        manager.setNextAgeSignalsResult(AgeSignalsResult.builder().setAgeLower(16).setAgeUpper(17).build())
        assertEquals(17, age().upper())
        manager.setNextAgeSignalsResult(AgeSignalsResult.builder().setAgeLower(18).build())
        assertNull(age().upper())
    }

    @Test
    fun everyErrorCodeByNameAndKind() = runBlocking {
        val codes = AgeSignalsErrorCode::class.java.fields.filter { it.type == Int::class.javaPrimitiveType }.associate { it.getInt(null) to it.name }
        assertTrue("$codes", codes.size > 10)
        for ((code, name) in codes) {
            if (code == AgeSignalsErrorCode.NO_ERROR) continue
            manager.setNextAgeSignalsException(AgeSignalsException(code))
            val failure = expectThrows<AgeFailure>(name) { age().upper() }
            assertEquals(name, failure.code)
            // Google's table: from -1 to -8 a later attempt can succeed.
            assertEquals(name, code in -8..-1, failure.retryable)
        }
        manager.setNextApplicableAgeFeaturesException(AgeSignalsException(AgeSignalsErrorCode.NETWORK_ERROR))
        assertEquals("NETWORK_ERROR", expectThrows<AgeFailure>("features") { age().mandatory() }.code)
        manager.setNextRequestAgeSignalsAccessException(AgeSignalsException(AgeSignalsErrorCode.APP_NOT_OWNED))
        assertEquals("APP_NOT_OWNED", expectThrows<AgeFailure>("access") { age().access() }.code)
    }
}
