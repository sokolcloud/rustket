/// Errors returned to the Swift and Kotlin code.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum FfiError {
    // Not `message`: in Kotlin that field would clash with Throwable.message.
    #[error("internal error: {reason}")]
    Internal { reason: String },
    #[error("invalid argument: {reason}")]
    InvalidArgument { reason: String },
}

impl FfiError {
    pub(crate) fn internal(reason: impl Into<String>) -> Self {
        Self::Internal {
            reason: reason.into(),
        }
    }

    pub(crate) fn invalid_argument(reason: impl Into<String>) -> Self {
        Self::InvalidArgument {
            reason: reason.into(),
        }
    }
}

/// A foreign callback that throws something other than `FfiError` (or breaks the
/// FFI contract) becomes `Internal` instead of a panic in the generated code.
impl From<uniffi::UnexpectedUniFFICallbackError> for FfiError {
    fn from(e: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::internal(format!("foreign callback failed: {}", e.reason))
    }
}
