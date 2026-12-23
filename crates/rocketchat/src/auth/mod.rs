//! Authentication helpers: 2FA codes, password digests, browser-based login URLs
//! (OAuth legacy/modern, SAML, CAS, "sign in with browser") and deep links.

mod deeplink;
mod oauth;

pub use deeplink::{AuthDeepLink, DeepLink, RoomDeepLink, parse_deep_link};
pub use oauth::{
    BrowserLogin, OAuthOptions, browser_login_url, cas_login, decode_oauth_state, modern_oauth_url,
    oauth_login, oauth_state, saml_login,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::TwoFactorMethod;

/// A second-factor code to send with a login or a protected request.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TwoFactorCode {
    pub code: String,
    pub method: TwoFactorMethod,
}

impl std::fmt::Debug for TwoFactorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TwoFactorCode")
            .field("method", &self.method)
            .finish_non_exhaustive()
    }
}

impl TwoFactorCode {
    /// A TOTP or e-mail code; spaces and dashes (`435-478` in e-mails) are removed, and digits
    /// of another script, which some keyboards type, become the 0 to 9 the server reads.
    pub fn new(code: &str, method: TwoFactorMethod) -> Self {
        Self {
            code: code
                .chars()
                .filter(|c| !c.is_whitespace() && *c != '-')
                .map(ascii_digit)
                .collect(),
            method,
        }
    }

    pub fn totp(code: &str) -> Self {
        Self::new(code, TwoFactorMethod::Totp)
    }

    pub fn email(code: &str) -> Self {
        Self::new(code, TwoFactorMethod::Email)
    }

    /// Password fallback for `x-2fa-method: password`: the code is the SHA-256 hex
    /// digest of the password.
    pub fn password(password: &str) -> Self {
        Self {
            code: sha256_hex(password),
            method: TwoFactorMethod::Password,
        }
    }
}

/// The zeros of scripts whose digits a keyboard can type (Arabic and Persian, the scripts of
/// India, Thai, Lao, Tibetan, Burmese, Khmer, full width); the other nine follow each.
const ZEROS: [char; 17] = [
    '\u{660}', '\u{6f0}', '\u{966}', '\u{9e6}', '\u{a66}', '\u{ae6}', '\u{b66}', '\u{be6}',
    '\u{c66}', '\u{ce6}', '\u{d66}', '\u{e50}', '\u{ed0}', '\u{f20}', '\u{1040}', '\u{17e0}',
    '\u{ff10}',
];

fn ascii_digit(c: char) -> char {
    ZEROS
        .iter()
        .filter_map(|zero| u32::from(c).checked_sub(u32::from(*zero)))
        .find_map(|n| char::from_digit(n, 10))
        .unwrap_or(c)
}

pub fn sha256_hex(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

/// Meteor password digest `{"digest": sha256_hex(password), "algorithm": "sha-256"}`,
/// accepted by REST `/login` and DDP `login`.
pub fn password_digest(password: &str) -> serde_json::Value {
    serde_json::json!({ "digest": sha256_hex(password), "algorithm": "sha-256" })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn digest() {
        assert_eq!(
            password_digest("alicepass")["digest"],
            sha256_hex("alicepass")
        );
        assert_eq!(
            sha256_hex("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(password_digest("x")["algorithm"], "sha-256");
    }

    #[test]
    fn code_normalisation() {
        assert_eq!(TwoFactorCode::email(" 435-478 ").code, "435478");
        assert_eq!(TwoFactorCode::password("abc").code, sha256_hex("abc"));
        assert_eq!(
            TwoFactorCode::password("\u{661}").code,
            sha256_hex("\u{661}")
        );
        assert!(!format!("{:?}", TwoFactorCode::totp("123456")).contains("123456"));
    }

    #[test]
    fn a_code_in_the_digits_of_another_script() {
        for code in [
            "\u{661}\u{662}\u{663}\u{664}\u{665}\u{660}",
            "\u{6f1}\u{6f2}\u{6f3} \u{6f4}\u{6f5}\u{6f0}",
            "\u{967}\u{968}\u{969}-\u{96a}\u{96b}\u{966}",
            "\u{e51}\u{e52}\u{e53}\u{e54}\u{e55}\u{e50}",
            "\u{ff11}2\u{ff13}\u{ff14}5\u{ff10}",
        ] {
            assert_eq!(TwoFactorCode::email(code).code, "123450");
        }
        // Every zero has its nine, and what is beside them stays; so does a backup code.
        for zero in ZEROS {
            let at = |n: u32| char::from_u32(u32::from(zero) + n).unwrap();
            assert_eq!(ascii_digit(at(0)), '0');
            assert_eq!(ascii_digit(at(9)), '9');
            assert_eq!(ascii_digit(at(10)), at(10));
            assert!((0..10).all(|n| at(n).is_numeric()));
        }
        assert_eq!(
            TwoFactorCode::totp("aB3d-9Z\u{e9}\u{b2}").code,
            "aB3d9Z\u{e9}\u{b2}"
        );
    }
}
