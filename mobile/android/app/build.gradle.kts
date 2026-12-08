plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
}

// The Rust workspace is the source of truth for the app version and for the version of the
// rustls-platform-verifier AAR (it must match the crate rustls-platform-verifier-android).
val repoRoot = rootProject.layout.projectDirectory.dir("../..")

fun cargoWorkspaceVersion(toml: String): String {
    var inSection = false
    for (raw in toml.lineSequence()) {
        val line = raw.trim()
        if (line.startsWith("[")) {
            inSection = line == "[workspace.package]"
            continue
        }
        if (inSection) {
            Regex("""^version\s*=\s*"([^"]+)"""").find(line)?.let { return it.groupValues[1] }
        }
    }
    throw GradleException("Cargo.toml: no `version` in [workspace.package]")
}

fun cargoLockVersion(lock: String, crate: String): String {
    val versions = lock.split("[[package]]").drop(1)
        .filter { Regex("""(?m)^name\s*=\s*"([^"]+)"""").find(it)?.groupValues?.get(1) == crate }
        .map {
            Regex("""(?m)^version\s*=\s*"([^"]+)"""").find(it)?.groupValues?.get(1)
                ?: throw GradleException("Cargo.lock: package $crate has no version")
        }
    return when (versions.size) {
        1 -> versions.single()
        0 -> throw GradleException(
            "Cargo.lock: no [[package]] named $crate; the rustls-platform-verifier AAR version " +
                "is taken from it",
        )
        // Two copies: the AAR can match only one of them.
        else -> throw GradleException(
            "Cargo.lock holds ${versions.size} packages named $crate " +
                "(${versions.joinToString()}); the Rust workspace must resolve it to exactly " +
                "one version, which the rustls-platform-verifier AAR is pinned to",
        )
    }
}

val appVersionName: String = providers
    .fileContents(repoRoot.file("Cargo.toml")).asText
    .map(::cargoWorkspaceVersion)
    .get()

// Release builds pass -Prustket.buildNumber=<1..99> (the tag android-v<version>-<build>):
// versionName <version>+<build>, versionCode from both (buildSrc AppVersion). Without it:
// the workspace version and version code 1.
val appVersion: rustket.version.AppVersion = rustket.version.AppVersion.of(
    appVersionName,
    providers.gradleProperty("rustket.buildNumber").orNull,
)

// Release signing from the environment only (docs/mobile.md, Releasing for Android): the
// keystore's path, its password, the key's alias and, optionally, the key's password (a PKCS12
// keystore has one password for both). None set: the release build is unsigned. Some set: the
// build fails, naming the missing ones.
val releaseSigningVars = listOf(
    "RUSTKET_ANDROID_KEYSTORE",
    "RUSTKET_ANDROID_KEYSTORE_PASSWORD",
    "RUSTKET_ANDROID_KEY_ALIAS",
)
val releaseSigningEnv: Map<String, String> = (releaseSigningVars + "RUSTKET_ANDROID_KEY_PASSWORD")
    .mapNotNull { name ->
        providers.environmentVariable(name).orNull?.takeIf(String::isNotEmpty)?.let { name to it }
    }
    .toMap()
val releaseSigningMissing = releaseSigningVars.filterNot(releaseSigningEnv::containsKey)
if (releaseSigningEnv.isNotEmpty() && releaseSigningMissing.isNotEmpty()) {
    throw GradleException(
        "release signing: ${releaseSigningMissing.joinToString()} not set " +
            "(set all of ${releaseSigningVars.joinToString()} or none)",
    )
}

val rustlsVerifierVersion: String = providers
    .fileContents(repoRoot.file("Cargo.lock")).asText
    .map { cargoLockVersion(it, "rustls-platform-verifier-android") }
    .get()

android {
    namespace = "io.github.sokolcloud.rustket"
    // Current AndroidX releases (Compose 1.13, core 1.19, lifecycle 2.11) require compiling
    // against API 37.1; the app's runtime behaviour is still governed by targetSdk.
    compileSdk {
        version = release(37) { minorApiLevel = 1 }
    }
    // The NDK build-rust.sh links with; AGP strips the JNI libraries with the same one.
    ndkVersion = "27.0.12077973"

    defaultConfig {
        applicationId = "io.github.sokolcloud.rustket"
        minSdk = 26
        targetSdk = 36
        versionCode = appVersion.code
        versionName = appVersion.name
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        ndk {
            abiFilters += listOf("arm64-v8a", "armeabi-v7a", "x86_64")
        }
    }

    if (releaseSigningMissing.isEmpty()) {
        signingConfigs {
            create("release") {
                storeFile = file(releaseSigningEnv.getValue("RUSTKET_ANDROID_KEYSTORE"))
                storeType = "PKCS12"
                storePassword = releaseSigningEnv.getValue("RUSTKET_ANDROID_KEYSTORE_PASSWORD")
                keyAlias = releaseSigningEnv.getValue("RUSTKET_ANDROID_KEY_ALIAS")
                keyPassword = releaseSigningEnv["RUSTKET_ANDROID_KEY_PASSWORD"]
                    ?: releaseSigningEnv.getValue("RUSTKET_ANDROID_KEYSTORE_PASSWORD")
                // minSdk 26: v2 and v3, no JAR signature (v1) in the APK.
                enableV1Signing = false
                enableV2Signing = true
                enableV3Signing = true
            }
        }
    }

    buildTypes {
        debug {
        }
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro",
            )
            if (releaseSigningMissing.isEmpty()) {
                signingConfig = signingConfigs.getByName("release")
            }
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    sourceSets {
        named("main") {
            // Filled by ../build-rust.sh (task buildRust): librustket_ffi.so per ABI in
            // build/rustJniLibs/<abi>/, and the UniFFI Kotlin bindings (package
            // io.github.sokolcloud.rustket.ffi) in build/generated/uniffi/.
            jniLibs.directories += "build/rustJniLibs"
            kotlin.directories += "build/generated/uniffi"
        }
    }

    packaging {
        jniLibs {
            // Store .so files uncompressed and page-aligned so they load straight from the APK
            // (the AGP default for minSdk >= 23, stated here explicitly).
            useLegacyPackaging = false
        }
    }

    lint {
        warningsAsErrors = true
        abortOnError = true
        // Checks whose result changes when a new library, plugin or platform version is
        // published or when a calendar date passes; version updates are deliberate.
        disable += setOf(
            "GradleDependency", // newer library version available
            "NewerVersionAvailable", // newer library version available (Maven lookup)
            "AndroidGradlePluginVersion", // newer AGP available
            "OldTargetApi", // newer platform than targetSdk released
            "ExpiredTargetSdkVersion", // Play policy deadline (date-dependent)
            "ExpiringTargetSdkVersion", // Play policy deadline (date-dependent)
            "PlaySdkIndexNonCompliant", // Google Play SDK Index data (network, changes daily)
            "PlaySdkIndexVulnerability", // Google Play SDK Index data (network, changes daily)
            "PlaySdkIndexDeprecated", // Google Play SDK Index data (network, changes daily)
            "PlaySdkIndexGenericIssues", // Google Play SDK Index data (network, changes daily)
        )
    }
}

// Builds the Rust library, the host library and the Kotlin bindings. Cargo decides what is out
// of date, so the task always runs. CI runs the script itself and passes
// -Prustket.skipRustBuild=true.
val skipRustBuild: Boolean = providers.gradleProperty("rustket.skipRustBuild")
    .map(String::toBoolean)
    .getOrElse(false)
// The NDK AGP resolves from sdk.dir (local.properties) or ANDROID_HOME and ndkVersion, unless
// ANDROID_NDK_HOME is already set.
val ndkDirectory: Provider<Directory> = androidComponents.sdkComponents.ndkDirectory
val buildRust = tasks.register<Exec>("buildRust") {
    group = "build"
    description = "Builds librustket_ffi for the app ABIs and the host, and the Kotlin bindings."
    enabled = !skipRustBuild
    commandLine(rootProject.layout.projectDirectory.file("build-rust.sh").asFile.absolutePath)
    val ndk = ndkDirectory
    doFirst {
        if (!environment.containsKey("ANDROID_NDK_HOME")) {
            environment("ANDROID_NDK_HOME", ndk.get().asFile.absolutePath)
        }
    }
}
tasks.named("preBuild") { dependsOn(buildRust) }

// JVM unit tests load the host build of the Rust library through JNA. The library is found at
// execution time, after buildRust has run. Without it the tests that need it skip themselves,
// unless rustket.requireHostLib is true (the default when buildRust runs; CI sets it): then the
// test task fails.
val hostLibDir: File = providers.gradleProperty("rustket.hostLibDir")
    .map { file(it) }
    .getOrElse(layout.buildDirectory.dir("rustHostLib").get().asFile)
val hostLibNames = listOf("librustket_ffi.so", "librustket_ffi.dylib")
val requireHostLib: Boolean = providers.gradleProperty("rustket.requireHostLib")
    .map(String::toBoolean)
    .getOrElse(!skipRustBuild)

class HostLibraryOverride(@get:Internal val dir: File, @get:Internal val names: List<String>) :
    CommandLineArgumentProvider {
    override fun asArguments(): Iterable<String> {
        val lib = names.map { File(dir, it) }.firstOrNull { it.isFile } ?: return emptyList()
        return listOf("-Duniffi.component.rustket_ffi.libraryOverride=${lib.absolutePath}")
    }
}

// The REST stub of the JVM tests serves the fixtures captured from the dev server, read in
// place rather than copied. The directory's contents are the input (relative paths), not
// where the repository is checked out.
class FixturesDir(
    @get:InputDirectory @get:PathSensitive(PathSensitivity.RELATIVE) val dir: File,
) : CommandLineArgumentProvider {
    override fun asArguments(): Iterable<String> = listOf("-Drustket.fixturesDir=${dir.absolutePath}")
}

val fixturesDir: File = repoRoot.dir("crates/rocketchat/tests/fixtures").asFile

// The core's HTTP client takes a proxy from the environment and does not bypass loopback by
// itself: the test JVM gets 127.0.0.1 and localhost added to NO_PROXY and no_proxy (after what
// both held), so a proxy in the environment never sends the stub tests' requests away or makes
// them skip.
val noProxyForTests: String = listOf("NO_PROXY", "no_proxy")
    .mapNotNull { providers.environmentVariable(it).orNull }
    .flatMap { it.split(',') }
    .map(String::trim)
    .filter(String::isNotEmpty)
    .plus(listOf("127.0.0.1", "localhost"))
    .distinct()
    .joinToString(",")
// Opt-in live tests (LiveFlowTest): -Prustket.liveServer=http://localhost:3000, never a
// production server. Without it they skip themselves.
val liveServer: String? = providers.gradleProperty("rustket.liveServer").orNull

tasks.withType<Test>().configureEach {
    inputs.files(hostLibNames.map { File(hostLibDir, it) })
        .withPropertyName("rustHostLib")
        .withPathSensitivity(PathSensitivity.NONE)
        .optional()
    jvmArgumentProviders.add(FixturesDir(fixturesDir))
    // GeneratedStringsTest reads the locale files in place: a change to them runs it again.
    inputs.dir(repoRoot.dir("crates/rustket/locales"))
        .withPropertyName("desktopLocales")
        .withPathSensitivity(PathSensitivity.RELATIVE)
    inputs.dir(repoRoot.dir("mobile/locales"))
        .withPropertyName("mobileLocales")
        .withPathSensitivity(PathSensitivity.RELATIVE)
    environment("NO_PROXY", noProxyForTests)
    environment("no_proxy", noProxyForTests)
    if (liveServer != null) {
        systemProperty("rustket.liveServer", liveServer)
        // A live run checks the server as it is now: never up to date, never from the cache.
        outputs.upToDateWhen { false }
        outputs.cacheIf { false }
    }
    jvmArgumentProviders.add(HostLibraryOverride(hostLibDir, hostLibNames))
    val dir = hostLibDir
    val names = hostLibNames
    val required = requireHostLib
    doFirst {
        if (required && names.none { File(dir, it).isFile }) {
            throw GradleException(
                "no host librustket_ffi in $dir (rustket.requireHostLib is true); " +
                    "run ../build-rust.sh or pass -Prustket.hostLibDir=<dir>",
            )
        }
    }
    testLogging {
        events("skipped", "failed")
    }
}

dependencies {
    val composeBom = platform(libs.compose.bom)
    implementation(composeBom)
    implementation(libs.compose.ui)
    implementation(libs.compose.material3)
    implementation(libs.compose.ui.tooling.preview)
    debugImplementation(libs.compose.ui.tooling)
    implementation(libs.activity.compose)
    implementation(libs.lifecycle.runtime.compose)
    implementation(libs.lifecycle.viewmodel.compose)
    implementation(libs.core.ktx)
    implementation(libs.androidx.annotation)
    implementation(libs.androidx.browser)
    implementation(libs.kotlinx.coroutines.android)
    // The AAR carries libjnidispatch.so for Android ABIs; unit tests use the plain jar with
    // the host's libjnidispatch.
    implementation(libs.jna) { artifact { type = "aar" } }
    testImplementation(libs.jna)
    implementation(libs.rustls.platform.verifier) {
        version { strictly(rustlsVerifierVersion) }
    }
    testImplementation(libs.junit)
    androidTestImplementation(libs.junit)
    androidTestImplementation(libs.androidx.test.runner)
    androidTestImplementation(libs.androidx.test.ext.junit)
}
