// Build logic of the app's Gradle scripts, in plain Java (no Kotlin DSL plugin to download).
// AppVersion computes the release version name and code (README.md, Versions).
plugins {
    java
}

tasks.withType<JavaCompile>().configureEach {
    options.release = 17
}

repositories {
    mavenCentral()
}

dependencies {
    testImplementation(libs.junit)
}

// Gradle builds only the jar of buildSrc; its tests run whenever that jar is rebuilt.
tasks.named("jar") { dependsOn("test") }
