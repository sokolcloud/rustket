pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        mavenCentral()
        // Android component (AAR) of the Rust crate rustls-platform-verifier. Served from a
        // GitHub raw URL, so it is limited to its own group and pinned by checksum in
        // gradle/verification-metadata.xml.
        exclusiveContent {
            forRepository {
                maven {
                    name = "rustlsPlatformVerifier"
                    url = uri(
                        "https://github.com/rustls/rustls-platform-verifier/raw/maven-archive/" +
                            "android-release-support/maven/",
                    )
                }
            }
            filter { includeGroup("org.rustls") }
        }
    }
}

rootProject.name = "rustket-android"
include(":app")
