plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
}

// What the compiler may compare by content, so that an unchanged row is not composed again.
composeCompiler {
    stabilityConfigurationFiles.add(layout.projectDirectory.file("compose-stability.conf"))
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

// The commit the build is made from: GITHUB_SHA, which GitHub sets in every workflow run (the
// workflows check out that commit). Unset or empty: a local build, which has no revision.
val gitRevision: String = providers.environmentVariable("GITHUB_SHA").orNull
    ?.takeIf(String::isNotEmpty)
    ?.also {
        if (!Regex("^[0-9a-f]{40}$").matches(it)) {
            throw GradleException("GITHUB_SHA is not a commit id (40 lower-case hex digits)")
        }
    }
    .orEmpty()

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

// The Firebase project of push notifications (docs/mobile.md, Push notifications): four values
// as Gradle properties or environment variables of these names, empty by default. With all four
// the app sets Firebase up itself when a token is wanted or one is to be deleted; with any missing
// it never touches Firebase. None of them is in the repository.
val fcmValueNames = listOf(
    "RUSTKET_FCM_APP_ID",
    "RUSTKET_FCM_API_KEY",
    "RUSTKET_FCM_PROJECT_ID",
    "RUSTKET_FCM_SENDER_ID",
)
val fcmValues: Map<String, String> = fcmValueNames.associateWith { name ->
    val value = (providers.gradleProperty(name).orNull ?: providers.environmentVariable(name).orNull).orEmpty().trim()
    // Firebase's ids and keys: letters, digits, ':', '-', '_' and '.'; anything else (a quote
    // that would end the BuildConfig string) fails the build.
    if (!Regex("^[A-Za-z0-9:._-]*$").matches(value)) throw GradleException("$name is not a Firebase value")
    value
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
        buildConfigField("String", "GIT_REVISION", "\"$gitRevision\"")
        fcmValues.forEach { (name, value) -> buildConfigField("String", name, "\"$value\"") }
        // The manifest entry io.github.sokolcloud.rustket.revision. "git:" keeps it text: aapt2
        // stores a value that reads as a number as one (an id 000…0123 becomes 123, 000…1e10
        // a float).
        manifestPlaceholders["rustketRevision"] =
            if (gitRevision.isEmpty()) "unknown" else "git:$gitRevision"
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
            // AGP looks for .git at the Gradle root (mobile/android) and would ship a
            // version-control-info.textproto saying NO_SUPPORTED_VCS_FOUND; the manifest entry
            // records the commit instead.
            vcsInfo { include = false }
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
            // build/rustJniLibs/<abi>/, the UniFFI Kotlin bindings (package
            // io.github.sokolcloud.rustket.ffi) in build/generated/uniffi/, and the asset
            // THIRD-PARTY-NOTICES.txt in build/generated/notices/.
            jniLibs.directories += "build/rustJniLibs"
            kotlin.directories += "build/generated/uniffi"
            assets.directories += "build/generated/notices"
        }
    }

    bundle {
        language {
            // Every language in every install: the app's own language setting (the core's
            // ui.language) may pick one the device does not use, whose strings Play would
            // otherwise leave out.
            enableSplit = false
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

// The app's third-party notices (docs/mobile.md, Third-party notices): ../build-rust.sh writes
// them with packaging/notices.py --android; the Android libraries come from the table
// ../notices/libraries.txt. No build without them, and no library without a row.
val noticesFile: File = layout.buildDirectory.file("generated/notices/THIRD-PARTY-NOTICES.txt").get().asFile

abstract class CheckNoticesAsset : DefaultTask() {
    @get:Internal
    abstract val notices: RegularFileProperty

    @TaskAction
    fun check() {
        val file = notices.get().asFile
        if (!file.isFile || file.length() == 0L) {
            throw GradleException(
                "the third-party notices $file are missing or empty; run ../build-rust.sh " +
                    "(it writes them)",
            )
        }
    }
}

abstract class CheckNoticesTable : DefaultTask() {
    @get:InputFile
    @get:PathSensitive(PathSensitivity.NONE)
    abstract val table: RegularFileProperty

    /** The release runtime classpath's graph. */
    @get:Input
    abstract val root: Property<ResolvedComponentResult>

    private fun covers(pattern: String, module: String): Boolean =
        if (':' in pattern) {
            module.startsWith(pattern)
        } else {
            val group = module.substringBefore(':')
            group == pattern || group.startsWith("$pattern.")
        }

    @TaskAction
    fun check() {
        val file = table.get().asFile
        val patterns = file.readLines()
            .map(String::trim)
            .filter { it.isNotEmpty() && !it.startsWith("#") }
            .map { it.substringBefore(" | ").trim() }
        val repeated = patterns.groupingBy { it }.eachCount().filterValues { it > 1 }.keys
        if (repeated.isNotEmpty()) {
            throw GradleException("$file has more than one row for " + repeated.sorted().joinToString(", "))
        }
        val modules = sortedSetOf<String>()
        val seen = mutableSetOf<ResolvedComponentResult>()
        val queue = ArrayDeque(listOf(root.get()))
        while (queue.isNotEmpty()) {
            val component = queue.removeFirst()
            if (!seen.add(component)) continue
            (component.id as? ModuleComponentIdentifier)?.let { modules += "${it.group}:${it.module}" }
            component.dependencies
                .filterIsInstance<ResolvedDependencyResult>()
                .filterNot { it.isConstraint }
                .forEach { queue += it.selected }
        }
        val used = mutableSetOf<String>()
        val uncovered = modules.filter { module ->
            val row = patterns.filter { covers(it, module) }.maxByOrNull(String::length)
            row?.let(used::add)
            row == null
        }
        val unused = patterns.filterNot(used::contains)
        if (uncovered.isNotEmpty() || unused.isNotEmpty()) {
            val problems = uncovered.map { "no row covers $it" } + unused.map { "row $it covers no module" }
            throw GradleException(
                "$file does not match releaseRuntimeClasspath (every module needs a row, every " +
                    "row a module):\n  " + problems.joinToString("\n  "),
            )
        }
    }
}

val checkNoticesAsset = tasks.register<CheckNoticesAsset>("checkNoticesAsset") {
    group = "verification"
    description = "Fails when build-rust.sh has not written the third-party notices."
    notices.set(noticesFile)
    mustRunAfter(buildRust)
}
val checkNoticesTable = tasks.register<CheckNoticesTable>("checkNoticesTable") {
    group = "verification"
    description = "Fails when a module of releaseRuntimeClasspath has no row in ../notices/libraries.txt."
    table.set(rootProject.layout.projectDirectory.file("notices/libraries.txt"))
}
androidComponents {
    onVariants(selector().withBuildType("release")) { variant ->
        checkNoticesTable.configure {
            root.set(variant.runtimeConfiguration.incoming.resolutionResult.rootComponent)
        }
    }
}
tasks.named("preBuild") { dependsOn(checkNoticesAsset, checkNoticesTable) }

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

// RuleTable reads the rule tables both apps are tested with (docs/mobile.md, Rule tables) in
// place: a changed table runs the tests again.
class RulesDir(
    @get:InputDirectory @get:PathSensitive(PathSensitivity.RELATIVE) val dir: File,
) : CommandLineArgumentProvider {
    override fun asArguments(): Iterable<String> = listOf("-Drustket.rulesDir=${dir.absolutePath}")
}

val rulesDir: File = repoRoot.dir("mobile/rules").asFile

// NoticeBlocksTest cuts the generated third-party notices (noticesFile; checkNoticesAsset
// ensures they exist).
class NoticesFile(
    @get:InputFile @get:PathSensitive(PathSensitivity.NONE) val file: File,
) : CommandLineArgumentProvider {
    override fun asArguments(): Iterable<String> = listOf("-Drustket.noticesFile=${file.absolutePath}")
}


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
    jvmArgumentProviders.add(NoticesFile(noticesFile))
    jvmArgumentProviders.add(RulesDir(rulesDir))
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
    // The reason stands beside navigationevent in libs.versions.toml.
    constraints {
        implementation(libs.navigationevent)
        implementation(libs.navigationevent.compose)
    }
    implementation(libs.lifecycle.runtime.compose)
    implementation(libs.lifecycle.viewmodel.compose)
    implementation(libs.core.ktx)
    implementation(libs.androidx.annotation)
    implementation(libs.androidx.browser)
    implementation(libs.kotlinx.coroutines.android)
    // Push notifications (docs/mobile.md, Push notifications): no google-services plugin; the
    // app initialises Firebase itself and only when the build was given a project. Installations
    // comes with messaging; named for the delete of the installation ID.
    implementation(libs.firebase.messaging)
    implementation(libs.firebase.installations)
    // The age check of an installation from Google Play (../README.md, Age check): only
    // age/PlayAge.kt names it.
    implementation(libs.play.age.signals)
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
