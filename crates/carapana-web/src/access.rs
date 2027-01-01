//! Who may talk to the server.

use axum::http::{HeaderMap, Method, header};
use carapana_coordinator::{CoordinatorError, Device, Store};
use sha2::{Digest, Sha256};
use std::{io::Read, net::SocketAddr};

pub(crate) const COOKIE: &str = "carapana_device";
const PAIRING_MS: i64 = 10 * 60 * 1000;
const COOKIE_SECONDS: u32 = 180 * 24 * 60 * 60;

/// The addresses this server answers to. A page of another site that points its name here (DNS
/// rebinding) or sends a form here fails these checks.
#[derive(Clone, Debug)]
pub struct Access {
    origins: Vec<String>,
}

impl Access {
    pub fn new(listen: SocketAddr, origins: &[String]) -> Result<Self, CoordinatorError> {
        if listen.ip().is_unspecified() {
            return Err(refused(
                "choose one address to listen on; every network at once is not allowed",
            ));
        }
        let mut allowed = vec![format!("http://{listen}")];
        if listen.ip().is_loopback() {
            allowed.push(format!("http://localhost:{}", listen.port()));
        }
        for origin in origins {
            let origin = origin.trim_end_matches('/');
            let host = origin
                .strip_prefix("https://")
                .ok_or_else(|| refused("another address must start with https://"))?;
            if host.is_empty() || host.contains(['/', '@', '?', '#', ' ']) {
                return Err(refused(
                    "give only the address, such as https://host.ts.net:8443",
                ));
            }
            allowed.push(origin.to_ascii_lowercase());
        }
        Ok(Self { origins: allowed })
    }

    /// An address that is not only for this computer.
    pub(crate) fn reachable(&self) -> Option<&str> {
        self.origins
            .iter()
            .rev()
            .find(|origin| {
                !origin.starts_with("http://127.")
                    && !origin.starts_with("http://localhost")
                    && !origin.starts_with("http://[::1]")
            })
            .map(String::as_str)
    }

    fn of_host(&self, headers: &HeaderMap) -> Option<&str> {
        let host = text(headers, header::HOST)?.to_ascii_lowercase();
        self.origins
            .iter()
            .find(|origin| origin.split("://").nth(1) == Some(host.as_str()))
            .map(String::as_str)
    }

    /// The address the browser used, when it is one of ours. A change also needs the browser to say
    /// that our own page asked for it.
    pub(crate) fn admit(&self, method: &Method, headers: &HeaderMap) -> Option<&str> {
        let own = self.of_host(headers)?;
        let reads = method == Method::GET || method == Method::HEAD;
        if reads {
            return Some(own);
        }
        let json = text(headers, header::CONTENT_TYPE)
            .is_some_and(|kind| kind.split(';').next() == Some("application/json"));
        (json && text(headers, header::ORIGIN) == Some(own)).then_some(own)
    }
}

fn refused(message: &str) -> CoordinatorError {
    CoordinatorError::Refused(message.to_owned())
}

fn text(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    headers.get(name)?.to_str().ok()
}

fn secret() -> Result<String, CoordinatorError> {
    let mut bytes = [0_u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(hex(&bytes))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What is stored instead of a secret. The secrets are random, so one round is enough.
fn digest(secret: &str) -> String {
    hex(&Sha256::digest(secret.as_bytes()))
}

/// A link that pairs one browser, once, in the next ten minutes. The code stays after `#`, so it is
/// never sent in an address nor written to a log.
pub fn pairing_link(store: &Store, origin: &str, now_ms: i64) -> Result<String, CoordinatorError> {
    let code = secret()?;
    store.save_pairing_code(&digest(&code), now_ms + PAIRING_MS)?;
    Ok(format!("{}/parear#{code}", origin.trim_end_matches('/')))
}

/// Trade a code for a token, and give the cookie that carries it.
pub(crate) fn pair(
    store: &mut Store,
    origin: &str,
    code: &str,
    name: &str,
    now_ms: i64,
) -> Result<Option<String>, CoordinatorError> {
    let token = secret()?;
    let name: String = name.trim().chars().take(60).collect();
    let name = if name.is_empty() { "Aparelho" } else { &name };
    let device = store.pair_device(&digest(code), name, &digest(&token), now_ms)?;
    let secure = if origin.starts_with("https://") {
        "; Secure"
    } else {
        ""
    };
    Ok(device.map(|_| {
        format!(
            "{COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={COOKIE_SECONDS}{secure}"
        )
    }))
}

pub(crate) fn token_digest(headers: &HeaderMap) -> Option<String> {
    text(headers, header::COOKIE)?
        .split(';')
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == COOKIE)
        .map(|(_, token)| digest(token))
}

pub(crate) fn device(
    store: &Store,
    headers: &HeaderMap,
) -> Result<Option<Device>, CoordinatorError> {
    match token_digest(headers) {
        Some(digest) => store.device(&digest),
        None => Ok(None),
    }
}
