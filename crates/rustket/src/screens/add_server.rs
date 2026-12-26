//! "Add a workspace": URL entry, server check, certificate prompt.
//! Strings: `locales/add_server.yml`.

use crate::i18n::t;
use iced::widget::{column, container};
use iced::{Element, Length, Task};
use rocketchat::tls::Fingerprint;
use rocketchat::{CertificateInfo, ServerUrl};
use rustket_core::cleartext::insecure_url;
use rustket_ui::icon::Icon;
use rustket_ui::style;
use rustket_ui::theme::{SPACE_2, SPACE_3, SPACE_4, TEXT_CAPTION, font_mono};
use rustket_ui::widget::{
    BannerKind, above, banner, dialog, ghost_button, primary_button, secondary_button, text,
    text_field,
};

use super::cert::CertView;
use super::login::{ProbeError, ServerProbe, probe};

pub const URL_INPUT_ID: &str = "add-server-url";

#[derive(Debug, Clone)]
pub enum Message {
    UrlChanged(String),
    Submit,
    Checked(u64, ServerUrl, Result<Box<ServerProbe>, ProbeError>),
    TrustCertificate,
    RejectCertificate,
    /// "Proxy…": the app opens the dialog.
    Proxy,
    Cancel,
}

/// What the parent should do after an update.
#[derive(Debug, Clone)]
pub enum Out {
    None,
    Added {
        probe: Box<ServerProbe>,
        pins: Vec<(String, Fingerprint)>,
    },
    Proxy,
    Cancel,
}

#[derive(Debug, Clone)]
pub struct CertPrompt {
    pub url: ServerUrl,
    pub host: String,
    pub chain: Vec<CertificateInfo>,
    pub views: Vec<CertView>,
}

#[derive(Debug, Default)]
pub struct AddServer {
    pub url: String,
    pub busy: bool,
    pub error: Option<String>,
    /// Pins the user approved during this flow (host-bound).
    pub pins: Vec<(String, Fingerprint)>,
    pub cert_prompt: Option<CertPrompt>,
    /// A cancel button is shown when other servers exist.
    pub can_cancel: bool,
    /// Identifies the current check; results of older checks are ignored.
    attempt: u64,
}

impl AddServer {
    pub fn new(can_cancel: bool) -> Self {
        Self {
            can_cancel,
            ..Self::default()
        }
    }

    pub fn with_url(mut self, url: &str) -> Self {
        self.url = url.to_owned();
        self
    }

    /// The address is refused before any request (the enterprise policy):
    /// a running check is abandoned and `reason` shows inline.
    pub fn refuse(&mut self, reason: String) {
        self.busy = false;
        self.attempt += 1;
        self.cert_prompt = None;
        self.error = Some(reason);
    }

    /// `existing`: URLs of configured servers (duplicates are rejected).
    pub fn update(&mut self, msg: Message, existing: &[ServerUrl]) -> (Task<Message>, Out) {
        match msg {
            Message::UrlChanged(s) => {
                self.url = s;
                self.error = None;
                // Editing the address abandons a running check.
                self.busy = false;
                self.attempt += 1;
            }
            Message::Submit => {
                if self.busy {
                    return (Task::none(), Out::None);
                }
                let url = match ServerUrl::parse(&self.url) {
                    Ok(u) => u,
                    Err(e) => {
                        self.error = Some(t!("add_server.invalid_url", reason = e).into_owned());
                        return (Task::none(), Out::None);
                    }
                };
                if existing.iter().any(|u| u.as_str() == url.as_str()) {
                    self.error = Some(t!("add_server.duplicate").into_owned());
                    return (Task::none(), Out::None);
                }
                return (self.check(url), Out::None);
            }
            Message::Checked(attempt, url, result) => {
                if attempt != self.attempt || !self.busy {
                    return (Task::none(), Out::None);
                }
                self.busy = false;
                match result {
                    Ok(probe) => {
                        return (
                            Task::none(),
                            Out::Added {
                                probe,
                                pins: std::mem::take(&mut self.pins),
                            },
                        );
                    }
                    Err(ProbeError::Certificate { host, chain }) if !chain.is_empty() => {
                        self.cert_prompt = Some(CertPrompt {
                            url,
                            host,
                            views: chain.iter().map(CertView::new).collect(),
                            chain,
                        });
                    }
                    Err(e) => self.error = Some(e.user_text()),
                }
            }
            Message::TrustCertificate => {
                if let Some(p) = self.cert_prompt.take()
                    && let Some(leaf) = p.chain.first()
                {
                    let pin = (p.host.clone(), leaf.sha256);
                    if !self.pins.contains(&pin) {
                        self.pins.push(pin);
                    }
                    return (self.check(p.url), Out::None);
                }
            }
            Message::RejectCertificate => {
                self.cert_prompt = None;
                self.error = Some(t!("add_server.certificate_rejected").into_owned());
            }
            Message::Proxy => return (Task::none(), Out::Proxy),
            Message::Cancel => return (Task::none(), Out::Cancel),
        }
        (Task::none(), Out::None)
    }

    fn check(&mut self, url: ServerUrl) -> Task<Message> {
        self.busy = true;
        self.error = None;
        self.attempt += 1;
        let attempt = self.attempt;
        let pins = self.pins.clone();
        Task::perform(
            async move {
                let r = probe(url.clone(), pins).await.map(Box::new);
                (url, r)
            },
            move |(url, r)| Message::Checked(attempt, url, r),
        )
    }

    pub fn view(&self) -> Element<'_, Message> {
        let warning = ServerUrl::parse(&self.url)
            .is_ok_and(|u| insecure_url(&u))
            .then(|| banner(BannerKind::Warning, t!("login.http_warning"), None));
        let mut body = column![
            text_field(t!("add_server.url_label"), &self.url, Message::UrlChanged)
                .placeholder(t!("add_server.url_placeholder"))
                .help(t!("add_server.url_help"))
                .error(self.error.clone())
                .id(URL_INPUT_ID)
                .on_submit(Message::Submit),
            above(
                warning,
                SPACE_4,
                primary_button(
                    t!("add_server.connect"),
                    (!self.url.trim().is_empty()).then_some(Message::Submit)
                )
                .loading(self.busy)
                .width(Length::Fill)
            ),
        ]
        .spacing(SPACE_4);
        // Without a workspace there is no way to the settings.
        body = body
            .push(ghost_button(t!("add_server.proxy"), Some(Message::Proxy)).width(Length::Fill));
        if self.can_cancel {
            body = body.push(
                ghost_button(t!("add_server.cancel"), Some(Message::Cancel)).width(Length::Fill),
            );
        }
        super::card(
            t!("add_server.title").into_owned(),
            Some(t!("add_server.subtitle").into_owned()),
            body.into(),
        )
    }

    /// The certificate dialog, when a server presented an untrusted
    /// certificate. `exceptions`: the policy allows accepting it; without,
    /// the dialog says so and offers no accept action.
    pub fn overlay(&self, exceptions: bool) -> Option<Element<'_, Message>> {
        let p = self.cert_prompt.as_ref()?;
        let leaf = p.views.first()?;
        let mut body = column![
            banner(
                BannerKind::Warning,
                t!("add_server.cert_warning", host = p.host),
                None
            ),
            text(t!("add_server.cert_subject"))
                .size(TEXT_CAPTION)
                .style(style::text_secondary),
            text(
                leaf.subject
                    .clone()
                    .unwrap_or_else(|| t!("add_server.cert_unknown").into_owned())
            ),
        ]
        .spacing(SPACE_2);
        if let Some(issuer) = &leaf.issuer {
            body = body
                .push(
                    text(t!("add_server.cert_issuer"))
                        .size(TEXT_CAPTION)
                        .style(style::text_secondary),
                )
                .push(text(issuer.clone()));
        }
        body = body
            .push(
                text(t!("add_server.cert_fingerprint"))
                    .size(TEXT_CAPTION)
                    .style(style::text_secondary),
            )
            .push(
                container(
                    text(leaf.fingerprint.clone())
                        .font(font_mono())
                        .size(TEXT_CAPTION)
                        .wrapping(text::Wrapping::WordOrGlyph),
                )
                .padding(SPACE_3)
                .width(Length::Fill)
                .style(style::container_code_block),
            );
        let mut buttons = vec![
            secondary_button(
                t!("add_server.cert_reject"),
                Some(Message::RejectCertificate),
            )
            .into(),
        ];
        if exceptions {
            body = body.push(
                text(t!("add_server.cert_hint"))
                    .size(TEXT_CAPTION)
                    .style(style::text_secondary),
            );
            buttons.push(
                primary_button(t!("add_server.cert_trust"), Some(Message::TrustCertificate))
                    .icon(Icon::ShieldCheck)
                    .into(),
            );
        } else {
            body = body.push(banner(
                BannerKind::Error,
                t!("policy.cert_exceptions_off"),
                None,
            ));
        }
        Some(dialog(
            t!("add_server.cert_title"),
            body,
            buttons,
            Some(Message::RejectCertificate),
        ))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn prompted() -> AddServer {
        let chain = vec![CertificateInfo::from_der(b"leaf")];
        AddServer {
            cert_prompt: Some(CertPrompt {
                url: ServerUrl::parse("https://self-signed.example").unwrap(),
                host: "self-signed.example".into(),
                views: chain.iter().map(CertView::new).collect(),
                chain,
            }),
            ..AddServer::new(false)
        }
    }

    /// Without certificate exceptions the dialog offers no accept action
    /// and says why (docs/policy.md section 9.2).
    #[test]
    fn certificate_dialog_without_exceptions() {
        rust_i18n::set_locale("en");
        let a = prompted();
        let with = crate::tree_probe::texts(a.overlay(true).unwrap());
        assert!(
            with.iter().any(|t| t == "Trust this certificate"),
            "{with:?}"
        );
        let without = crate::tree_probe::texts(a.overlay(false).unwrap());
        assert!(
            !without.iter().any(|t| t == "Trust this certificate"),
            "{without:?}"
        );
        assert!(
            without
                .iter()
                .any(|t| t == "Your organization does not allow certificate exceptions"),
            "{without:?}"
        );
        assert!(without.iter().any(|t| t == "Cancel"));
    }

    // The fingerprint is one unbreakable word: it ran past its block and
    // the dialog, and its end, which the user compares, was not readable.
    #[test]
    fn fingerprint_breaks_inside_its_block() {
        let a = prompted();
        let fp = a.cert_prompt.as_ref().unwrap().views[0].fingerprint.clone();
        // The window's narrowest width: the dialog is narrower still.
        let o = crate::tree_probe::overflow(a.overlay(true).unwrap(), 480.0, 600.0);
        assert!(!o.overdrawn.contains(&fp), "{:?}", o.overdrawn);
    }

    /// An address on plain http is shown with its scheme and the warning;
    /// this device's and https ones are not warned of.
    #[test]
    fn http_addresses_are_warned_of() {
        let warned = |url: &str| {
            let a = AddServer::new(false).with_url(url);
            crate::tree_probe::texts(a.view()).contains(&t!("login.http_warning").into_owned())
        };
        assert!(warned("http://chat.example.org"));
        assert!(warned(" HTTP://192.168.1.10:3000/chat"));
        for url in [
            "",
            "http://",
            "chat.example.org",
            "https://chat.example.org",
            "http://localhost:3000",
            "http://127.0.0.1",
        ] {
            assert!(!warned(url), "{url}");
        }
    }

    /// A refusal abandons a running check and shows inline.
    #[test]
    fn refuse_abandons_the_check() {
        let mut a = prompted();
        let _ = a.check(ServerUrl::parse("https://x.example").unwrap());
        assert!(a.busy);
        a.refuse("no".into());
        assert!(!a.busy);
        assert!(a.cert_prompt.is_none());
        assert_eq!(a.error.as_deref(), Some("no"));
        // The abandoned check's result is ignored.
        let (_, out) = a.update(
            Message::Checked(
                a.attempt - 1,
                ServerUrl::parse("https://x.example").unwrap(),
                Err(ProbeError::Other(crate::error::Failure::from(
                    rocketchat::Error::Url("x".into()),
                ))),
            ),
            &[],
        );
        assert!(matches!(out, Out::None));
        assert_eq!(a.error.as_deref(), Some("no"));
    }
}
