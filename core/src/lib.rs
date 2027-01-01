//! PS5Upload for the Nintendo Switch: the console client, the app and its drawing. The C side
//! (`shim/`) only hands over input and a frame buffer; the same code runs on Linux for the tests.
/// A log line, as ps5upload's code writes them. Debug lines only with PS5NX_DEBUG (tests).
macro_rules! clog {
    (Debug, $cat:expr, $($a:tt)*) => { if crate::sys::debug() { crate::sys::log(&format!($($a)*)) } };
    ($lv:ident, $cat:expr, $($a:tt)*) => { crate::sys::log(&format!($($a)*)) };
}
macro_rules! core_debug {
    ($($a:tt)*) => { crate::clog!(Debug, "rp", $($a)*) };
}
pub(crate) use {clog, core_debug};

#[rustfmt::skip]
pub mod app_gen; // copied from ps5upload (engine/crates/ps5upload-ava1), generated there
pub mod app;
mod around;
pub mod away;
pub mod cheats;
pub use around::*;
pub mod client;
pub mod clip;
pub mod clipplay;
#[rustfmt::skip]
pub mod ddp; // copied from ps5upload, like rp_* and remoteplay
pub mod discover;
pub mod ffi;
pub mod gfx;
pub mod guest;
pub mod launch;
pub mod local;
pub mod pic;
pub mod play;
pub mod portal;
#[cfg(test)]
mod play_test;
#[rustfmt::skip]
pub mod remoteplay;
#[rustfmt::skip]
pub mod rp_login_pin;
#[rustfmt::skip]
pub mod rp_regist;
#[rustfmt::skip]
mod rp_regist_keys;
#[rustfmt::skip]
pub mod rp_session;
#[rustfmt::skip]
pub mod rp_stream;
pub mod lang;
mod names;
pub mod saves;
pub mod shots;
#[cfg(not(target_os = "horizon"))]
pub mod standin;
pub mod sys;
pub mod tailnet; // copied from ps5upload (engine/crates/ps5upload-tailnet)
pub mod transfer;
pub mod update;
pub mod view;

pub mod gen {
    pub use crate::app_gen::*;
    pub use ava1::gen::*;
}
