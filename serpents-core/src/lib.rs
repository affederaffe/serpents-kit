//! # serpents-core
//!
//! What messengers have in common, so that one UI serves several: the data
//! types ([`model`], [`info`], [`event`], [`error`]), a local database
//! ([`store`]), themes and settings. What the service is and what its
//! addresses mean, the app says ([`service`]).

pub mod actions;
pub mod backend;
pub mod config;
pub mod error;
pub mod event;
pub mod i18n;
pub mod info;
pub mod media;
pub mod model;
pub mod service;
pub mod shared;
pub mod sticker_file;
pub mod store;
pub mod theme;

pub use actions::{CallControl, ChatAction, GroupAction, RemoteVideoFrame, VideoData, VideoEndpoints};
pub use config::{AppearanceConfig, Config, Density, PrivacyConfig, Style};
pub use error::{Error, Fault, Result};
pub use event::{Event, HistoryEnd, CallPhase, PeerVideo};
pub use model::*;
