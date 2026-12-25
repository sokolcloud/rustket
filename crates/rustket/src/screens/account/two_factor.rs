//! Second-factor prompt for protected account calls (the login 2FA dialog
//! pattern): an operation fails with `totp-required`, the user enters a TOTP /
//! e-mail code or the password, and the same operation is repeated with the
//! `x-2fa-code` / `x-2fa-method` headers.

use crate::i18n::t;
use iced::widget::{column, row};
use iced::{Alignment, Element, Task};
use rocketchat::auth::TwoFactorCode;
use rocketchat::models::User;
use rocketchat::{Credentials, Error as RcError, TwoFactorChallenge, TwoFactorMethod};
use rustket_ui::icon::Icon;
use rustket_ui::style;
use rustket_ui::theme::{SPACE_2, SPACE_3, TEXT_BODY, TEXT_CAPTION};
use rustket_ui::widget::{
    dialog, ghost_button, primary_button, secondary_button, text, text_field,
};
use serde_json::Value;

use super::{Message, api};
use crate::component::Ctx;
use crate::error::{Failure, Res};

pub const INPUT_ID: &str = "account-2fa";

/// A call that may ask for a second factor.
#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    SaveProfile { data: Value },
    GenerateToken { name: String, bypass: bool },
    RegenerateToken(String),
    RemoveToken(String),
    DisableEmail2fa,
    EnableTotp,
    ValidateTotp { code: String },
    ResetE2eKey,
}

/// Result of a successful [`Op`].
#[derive(Debug, Clone)]
pub enum Done {
    Profile(Box<User>),
    /// A new personal access token and the user it is for.
    Token {
        name: String,
        made: Credentials,
    },
    Removed(String),
    EmailDisabled,
    TotpStarted(api::TotpSetup),
    /// Backup codes, or `None` for a wrong TOTP code.
    TotpVerified(Option<Vec<String>>),
    E2eReset,
}

/// Runs `op` (with `code` when the user already gave one).
pub fn run(ctx: &Ctx<'_>, op: Op, code: Option<TwoFactorCode>) -> Task<Message> {
    let tag = op.clone();
    ctx.rest_task(
        move |rest| async move {
            // The user of the call: a sign-out during it empties the client.
            let uid = rest.user_id().unwrap_or_default();
            let made = move |token| Credentials::new(uid, token);
            match op {
                Op::SaveProfile { data } => rest
                    .update_own_basic_info(data, code)
                    .await
                    .map(|u| Done::Profile(Box::new(u))),
                Op::GenerateToken { name, bypass } => {
                    api::generate_token(&rest, &name, bypass, code)
                        .await
                        .map(made)
                        .map(|made| Done::Token { name, made })
                }
                Op::RegenerateToken(name) => api::regenerate_token(&rest, &name, code)
                    .await
                    .map(made)
                    .map(|made| Done::Token { name, made }),
                Op::RemoveToken(name) => api::remove_token(&rest, &name, code)
                    .await
                    .map(|()| Done::Removed(name)),
                Op::DisableEmail2fa => api::email_2fa_disable(&rest, code)
                    .await
                    .map(|()| Done::EmailDisabled),
                Op::EnableTotp => api::totp_enable(&rest, code).await.map(Done::TotpStarted),
                Op::ValidateTotp { code: totp } => api::totp_validate(&rest, &totp, code)
                    .await
                    .map(Done::TotpVerified),
                // `users.resetE2EKey` (own end-to-end encryption keys).
                Op::ResetE2eKey => rest
                    .e2e_reset_own_key(code.as_ref())
                    .await
                    .map(|()| Done::E2eReset),
            }
        },
        move |r| Message::Guarded(tag, r),
    )
}

#[derive(Debug, Clone)]
pub enum Msg {
    Code(String),
    Submit,
    Cancel,
    Resend,
    Resent(Res<()>),
    /// The code e-mailed when the prompt opened was sent (or not).
    Sent(Res<()>),
}

/// The open prompt.
#[derive(Debug, Clone)]
pub struct Prompt {
    pub op: Op,
    pub method: TwoFactorMethod,
    pub email_or_username: Option<String>,
    pub code: String,
    pub error: Option<String>,
    pub busy: bool,
    pub resent: bool,
}

impl Prompt {
    pub fn new(op: Op, ch: &TwoFactorChallenge) -> Self {
        let method = match ch.method {
            TwoFactorMethod::Unknown => TwoFactorMethod::Totp,
            ref m => m.clone(),
        };
        Self {
            op,
            method,
            email_or_username: ch.email_or_username.clone(),
            code: String::new(),
            error: None,
            busy: false,
            resent: false,
        }
    }

    /// A prompt opened before the call, for a factor the server is known to
    /// ask for (so the protected call is sent once, with the code).
    pub fn ahead(op: Op, method: TwoFactorMethod, email_or_username: Option<String>) -> Self {
        Self {
            op,
            method,
            email_or_username,
            code: String::new(),
            error: None,
            busy: false,
            resent: false,
        }
    }

    pub fn code(&self) -> TwoFactorCode {
        match self.method {
            TwoFactorMethod::Password => TwoFactorCode::password(&self.code),
            ref m => TwoFactorCode::new(&self.code, m.clone()),
        }
    }
}

/// What the account screen does with a failed guarded call.
#[derive(Debug)]
pub enum Outcome {
    /// Ask for (another) code.
    Prompt(Prompt),
    /// The prompt stays open with an error.
    Invalid,
    /// Rate limited while the prompt is open: it stays open (the code is
    /// kept) with the wait time.
    Wait(String),
    /// A real failure (prompt closed).
    Failed(Failure),
}

/// Classifies a failure of `op` given the currently open prompt.
pub fn on_failure(op: &Op, prompt: Option<&Prompt>, f: Failure) -> Outcome {
    let open = prompt.filter(|p| &p.op == op);
    match f.error() {
        RcError::TwoFactorInvalid(_) if open.is_some() => Outcome::Invalid,
        RcError::RateLimited { retry_after, .. } if open.is_some() => {
            Outcome::Wait(prompt_rate_limited(*retry_after))
        }
        RcError::TwoFactorRequired(ch) | RcError::TwoFactorInvalid(ch) => {
            let mut p = Prompt::new(op.clone(), ch);
            if matches!(f.error(), RcError::TwoFactorInvalid(_)) {
                p.error = Some(t!("account.tfa_invalid").into_owned());
            }
            Outcome::Prompt(p)
        }
        _ => Outcome::Failed(f),
    }
}

/// Whole seconds to wait, if the server said.
pub fn wait_secs(retry_after: Option<std::time::Duration>) -> Option<u64> {
    retry_after
        .map(|d| d.as_secs_f64().ceil() as u64)
        .filter(|s| *s > 0)
}

/// "Too many attempts, try again in N s" for the open prompt.
pub fn prompt_rate_limited(retry_after: Option<std::time::Duration>) -> String {
    match wait_secs(retry_after) {
        Some(s) => t!("account.tfa_rate_limited", s = s).into_owned(),
        None => t!("account.tfa_rate_limited_soon").into_owned(),
    }
}

pub fn view(p: &Prompt) -> Element<'_, Message> {
    let tf = |m| Message::Tfa(m);
    let (help, label) = match p.method {
        TwoFactorMethod::Email => (
            t!(
                "account.tfa_email_help",
                who = p.email_or_username.clone().unwrap_or_default()
            ),
            t!("account.tfa_code"),
        ),
        TwoFactorMethod::Password => (
            t!("account.tfa_password_help"),
            t!("account.current_password"),
        ),
        _ => (t!("account.tfa_totp_help"), t!("account.tfa_code")),
    };
    let password = p.method == TwoFactorMethod::Password;
    let mut body =
        column![text(help).size(TEXT_BODY).style(style::text_secondary)].spacing(SPACE_3);
    body = body.push(
        text_field(label, &p.code, move |s| tf(Msg::Code(s)))
            .password(password)
            .placeholder(if password { "" } else { "123456" })
            .id(INPUT_ID)
            .error(p.error.clone())
            .on_submit(tf(Msg::Submit)),
    );
    if p.method == TwoFactorMethod::Email {
        body = body.push(
            row![
                ghost_button(t!("account.tfa_resend"), Some(tf(Msg::Resend))).icon(Icon::RefreshCw),
                text(if p.resent {
                    t!("account.tfa_resent").into_owned()
                } else {
                    String::new()
                })
                .size(TEXT_CAPTION)
                .style(style::text_success),
            ]
            .spacing(SPACE_2)
            .align_y(Alignment::Center),
        );
    }
    dialog(
        t!("account.tfa_title"),
        body,
        vec![
            secondary_button(t!("account.cancel"), Some(tf(Msg::Cancel))).into(),
            primary_button(
                t!("account.tfa_verify"),
                (!p.code.trim().is_empty() && !p.busy).then_some(tf(Msg::Submit)),
            )
            .loading(p.busy)
            .into(),
        ],
        Some(tf(Msg::Cancel)),
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn challenge(method: &str) -> TwoFactorChallenge {
        TwoFactorChallenge::from_details(Some(&serde_json::json!({
            "method": method, "emailOrUsername": "bob", "availableMethods": [method]
        })))
    }

    #[test]
    fn required_opens_a_prompt_and_invalid_keeps_it() {
        let op = Op::RemoveToken("t1".into());
        let f = Failure::from(RcError::TwoFactorRequired(challenge("email")));
        let Outcome::Prompt(p) = on_failure(&op, None, f) else {
            panic!("prompt expected");
        };
        assert_eq!(p.method, TwoFactorMethod::Email);
        assert_eq!(p.email_or_username.as_deref(), Some("bob"));
        assert!(p.error.is_none());

        let f = Failure::from(RcError::TwoFactorInvalid(challenge("email")));
        assert!(matches!(on_failure(&op, Some(&p), f), Outcome::Invalid));

        // An invalid inline password without a prompt opens one with an error.
        let f = Failure::from(RcError::TwoFactorInvalid(challenge("password")));
        let Outcome::Prompt(p2) = on_failure(&op, None, f) else {
            panic!("prompt expected");
        };
        assert!(p2.error.is_some());

        let f = Failure::from(RcError::RateLimited {
            retry_after: Some(std::time::Duration::from_millis(41_200)),
            message: None,
        });
        let Outcome::Wait(text) = on_failure(&op, Some(&p), f.clone()) else {
            panic!("the prompt stays open");
        };
        assert!(text.contains("42"), "{text}");
        assert!(matches!(on_failure(&op, None, f), Outcome::Failed(_)));

        let f = Failure::from(RcError::Protocol("boom".into()));
        assert!(matches!(on_failure(&op, Some(&p), f), Outcome::Failed(_)));
    }

    #[test]
    fn codes_per_method() {
        let op = Op::DisableEmail2fa;
        let mut p = Prompt::new(op.clone(), &challenge("password"));
        p.code = "secret".into();
        let c = p.code();
        assert_eq!(c.method, TwoFactorMethod::Password);
        assert_eq!(c.code, rocketchat::auth::sha256_hex("secret"));
        let mut p = Prompt::new(op.clone(), &challenge("email"));
        p.code = "435-478".into();
        assert_eq!(p.code().code, "435478");
        let p = Prompt::new(op, &TwoFactorChallenge::from_details(None));
        assert_eq!(p.method, TwoFactorMethod::Totp);
    }
}
