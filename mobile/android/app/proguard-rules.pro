# JNA looks up its own classes, fields and callbacks by name from native code.
-keep class com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }
# JNA references desktop AWT classes that do not exist on Android.
-dontwarn java.awt.**

# UniFFI bindings are called from Rust through JNA by name (structures, callbacks).
-keep class io.github.sokolcloud.rustket.ffi.** { *; }

# rustls-platform-verifier calls these classes from Rust through JNI by name (from its README).
-keep, includedescriptorclasses class org.rustls.platformverifier.** { *; }

# NativeBridge.initTls is bound by its JNI symbol name
# (Java_io_github_sokolcloud_rustket_NativeBridge_initTls): the class and the method keep
# their names.
-keepclasseswithmembernames class io.github.sokolcloud.rustket.NativeBridge {
    native <methods>;
}

# No rule for the Kotlin implementations of the UniFFI callback interfaces (HostSecretStore,
# LogSink, ConnectionListener): Rust reaches them through the kept JNA callback classes of
# io.github.sokolcloud.rustket.ffi, which call the interface methods from Kotlin code that R8
# sees; the overrides of the kept interface methods keep their names.
