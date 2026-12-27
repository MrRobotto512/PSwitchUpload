//! What the Remote Play code copied from ps5upload expects around it there: its router (this app
//! has only the home network), its logging, and its calls to the helper.
pub mod route {
    use std::net::SocketAddr;
    use std::time::Duration;

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum Via {
        Lan,
    }
    impl Via {
        pub fn is_tailnet(&self) -> bool {
            false
        }
    }
    pub fn dial(_host: &str, _port: u16, _udp: bool) -> Option<SocketAddr> {
        None
    }
    pub fn via(_host: &str) -> Via {
        Via::Lan
    }
    pub fn way(_host: &str, _dialed: &str) -> &'static str {
        "the home network"
    }
    pub fn wait_for(_host: &str, home: Duration, _tailnet: Duration) -> Duration {
        home
    }
    pub fn home_failed(_host: &str, _what: &str) -> bool {
        false
    }
}

/// From ps5upload's `net.rs`.
pub mod net {
    use std::io;
    use std::net::SocketAddr;

    pub(crate) fn ipv4_first(found: impl IntoIterator<Item = SocketAddr>) -> Option<SocketAddr> {
        let found: Vec<SocketAddr> = found.into_iter().collect();
        found.iter().find(|a| a.is_ipv4()).or(found.first()).copied()
    }
    pub fn is_read_timeout(e: &io::Error) -> bool {
        matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
    }
    pub fn read_error_words(e: &io::Error, wait: std::time::Duration) -> String {
        if is_read_timeout(e) { format!("no answer within {} s", wait.as_secs().max(1)) } else { e.to_string() }
    }
    pub fn read_to_end_capped_into<R: io::Read>(r: R, cap: u64, out: &mut Vec<u8>) -> io::Result<()> {
        use io::Read as _;
        let start = out.len() as u64;
        r.take(cap.saturating_add(1)).read_to_end(out)?;
        if out.len() as u64 - start > cap {
            out.truncate((start + cap) as usize);
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("the reply is larger than {cap} bytes")));
        }
        Ok(())
    }
}

pub mod events {
    /// `host` without a port.
    pub fn console_host(addr: &str) -> String {
        let a = addr.trim();
        if let Some(rest) = a.strip_prefix('[') {
            return rest.split(']').next().unwrap_or(rest).into();
        }
        match a.split_once(':') {
            Some((h, p)) if !p.contains(':') => h.into(),
            _ => a.into(),
        }
    }
}

/// The names of the console's users are not asked for here.
pub mod profile {
    pub struct User {
        pub uid: i32,
        pub username: String,
    }
    pub struct Info {
        pub users: Vec<User>,
    }
    pub fn profile_info(_addr: &str) -> anyhow::Result<Info> {
        anyhow::bail!("not asked")
    }
}

/// Calls to the helper, for blocking code.
pub mod mgmt {
    use std::cell::RefCell;
    use std::sync::Arc;

    use anyhow::{anyhow, bail, Result};
    use ava1::wire::Message;

    use crate::client::Inner;

    pub mod m {
        pub const RP_REQUEST: u16 = 136;
        pub const RP_STATUS: u16 = 137;
        pub const RP_CANCEL: u16 = 138;
        pub const RP_READINESS: u16 = 139;
        pub const RP_ENABLE: u16 = 140;
    }

    type Helper = (tokio::runtime::Handle, Arc<Inner>);
    thread_local! {
        static HELPER: RefCell<Option<Helper>> = const { RefCell::new(None) };
    }

    /// Runs `f`, whose calls on this thread go through `inner`'s session.
    pub fn through<T>(rt: tokio::runtime::Handle, inner: Arc<Inner>, f: impl FnOnce() -> T) -> T {
        HELPER.set(Some((rt, inner)));
        let r = f();
        HELPER.set(None);
        r
    }

    pub fn call_keep(_addr: &str, method: u16, label: &str, body: &[u8]) -> Result<Vec<u8>> {
        let (rt, inner) = HELPER.with_borrow(Clone::clone).ok_or_else(|| anyhow!("not connected to the PS5's helper"))?;
        let args = crate::gen::MgmtText { body: body.to_vec(), more: None }.to_bytes().unwrap_or_default();
        match rt.block_on(inner.rpc(method, &args)) {
            Ok(r) => Ok(crate::gen::MgmtText::decode(&r).map_err(|e| anyhow!("{label}: {e}"))?.body),
            // An answer in full, sent as a refusal.
            Err(f) if f.status != 0 && f.cause.trim_start().starts_with('{') => Ok(f.cause.into_bytes()),
            Err(f) if f.status == 0 => bail!("{}", f.text()),
            Err(f) => bail!("the PS5 refused {label}: {}", f.text()),
        }
    }
}
