//! Rustket's push gateway: a Rocket.Chat server's `Push_gateway` points here. A `gcm`
//! token that our Firebase project accepts is sent through Firebase Cloud Messaging; an
//! `apn` token registered by Rustket's iPhone app is sent to Apple; everything else is
//! relayed as received to Rocket.Chat's gateway. See `docs/push-gateway.md`.

pub mod apns;
pub mod body;
pub mod breaker;
pub mod cache;
pub mod clock;
pub mod config;
pub mod decision;
pub mod fcm;
pub mod gateway;
pub mod http;
pub mod limits;
pub mod net;
pub mod oauth;
pub mod totals;
pub mod upstream;

pub use config::{Config, ConfigError};
pub use gateway::{Gateway, StartError};
pub use limits::Limits;
