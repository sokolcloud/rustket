//! Android only: the JNI entry point that hands rustls-platform-verifier the
//! JVM and an Android `Context`. Without it the first certificate check panics.

use std::sync::atomic::{AtomicBool, Ordering};

use jni::EnvUnowned;
use jni::errors::ThrowRuntimeExAndDefault;
use jni::jni_mangle;
use jni::objects::JObject;

static TLS_READY: AtomicBool = AtomicBool::new(false);

/// Whether `initTls` has succeeded in this process.
pub(crate) fn tls_ready() -> bool {
    TLS_READY.load(Ordering::Acquire)
}

/// `io.github.sokolcloud.rustket.NativeBridge.initTls(context: Context)`, an
/// instance method of the Kotlin `object`. Pass the application context: it is
/// kept for the life of the process. Later calls do nothing; a failure is
/// thrown as a `RuntimeException`.
#[jni_mangle("io.github.sokolcloud.rustket.NativeBridge")]
pub fn init_tls<'caller>(
    mut env: EnvUnowned<'caller>,
    _this: JObject<'caller>,
    context: JObject<'caller>,
) {
    env.with_env(|env| -> jni::errors::Result<()> {
        // Through rocketchat: the verifier keeps its JVM in a per-crate static, so the init
        // must reach the copy rocketchat verifies with.
        rocketchat::rustls_platform_verifier::android::init_with_env(env, context)?;
        TLS_READY.store(true, Ordering::Release);
        Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>();
}
