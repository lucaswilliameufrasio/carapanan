//! Sign-in with the tracker's own authorization server, found from the tracker's address.

use crate::{
    TrackerError, http_client, now_ms, read,
    saved::{Saved, folder_lock, save},
    send,
};
use oauth2::{
    AuthUrl, AuthorizationCode, ClientId, ClientSecret, CsrfToken, PkceCodeChallenge, RedirectUrl,
    RefreshToken, RequestTokenError, Scope, StandardErrorResponse, TokenResponse, TokenUrl,
    basic::{BasicClient, BasicErrorResponseType, BasicTokenResponse},
    reqwest::blocking::Client,
    url::Url,
};
use serde::Deserialize;
use std::{
    io::{self, BufRead, BufReader, ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    thread,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(5 * 60);
const MAX_REQUEST_LINE: u64 = 8 * 1024;
const MINIMUM_LIFE_MS: i64 = 60 * 1000;

/// What the operator says about the tracker.
pub struct Connection {
    /// What the screens call it.
    pub name: String,
    /// Its MCP address.
    pub url: String,
    pub client_id: String,
    pub client_secret: String,
    /// Port of the callback address registered for this client.
    pub port: u16,
}

impl Connection {
    /// The address to register for this client, letter by letter.
    pub fn callback(port: u16) -> String {
        format!("http://127.0.0.1:{port}/callback")
    }
}

/// Sign in and remember it. `open` receives the address where the operator signs in.
pub fn connect(
    data: &Path,
    connection: Connection,
    open: impl FnOnce(&str),
) -> Result<(), TrackerError> {
    let client = http_client()?;
    let servers = discover(&client, &connection.url)?;
    let listener = TcpListener::bind(("127.0.0.1", connection.port))?;
    let oauth = BasicClient::new(ClientId::new(connection.client_id.clone()))
        .set_client_secret(ClientSecret::new(connection.client_secret.clone()))
        .set_auth_uri(AuthUrl::new(servers.authorization_endpoint).map_err(invalid)?)
        .set_token_uri(TokenUrl::new(servers.token_endpoint.clone()).map_err(invalid)?)
        .set_redirect_uri(
            RedirectUrl::new(Connection::callback(connection.port)).map_err(invalid)?,
        );
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    let (address, state) = oauth
        .authorize_url(CsrfToken::new_random)
        .add_scope(Scope::new("openid".into()))
        .add_extra_param("resource", &connection.url)
        .set_pkce_challenge(challenge)
        .url();
    open(address.as_str());
    let code = wait_for_code(&listener, connection.port, state.secret())?;
    let answer = oauth
        .exchange_code(AuthorizationCode::new(code))
        .set_pkce_verifier(verifier)
        .add_extra_param("resource", &connection.url)
        .request(&client)
        .map_err(token_failure)?;
    let mut saved = Saved {
        name: connection.name,
        url: connection.url,
        token_endpoint: servers.token_endpoint,
        client_id: connection.client_id,
        client_secret: connection.client_secret,
        access_token: String::new(),
        refresh_token: None,
        expires_at_ms: 0,
    };
    accept(&mut saved, &answer);
    let _lock = folder_lock(data)?;
    Ok(save(data, &saved)?)
}

pub(crate) fn renew(saved: &mut Saved) -> Result<(), TrackerError> {
    let refresh = saved.refresh_token.clone().ok_or(TrackerError::SignIn)?;
    let answer = BasicClient::new(ClientId::new(saved.client_id.clone()))
        .set_client_secret(ClientSecret::new(saved.client_secret.clone()))
        .set_token_uri(TokenUrl::new(saved.token_endpoint.clone()).map_err(invalid)?)
        .exchange_refresh_token(&RefreshToken::new(refresh))
        .add_extra_param("resource", &saved.url)
        .request(&http_client()?)
        .map_err(token_failure)?;
    accept(saved, &answer);
    Ok(())
}

fn accept(saved: &mut Saved, answer: &BasicTokenResponse) {
    saved.access_token = answer.access_token().secret().clone();
    // A server that does not rotate it sends none, and the old one still works.
    if let Some(refresh) = answer.refresh_token() {
        saved.refresh_token = Some(refresh.secret().clone());
    }
    let life = answer
        .expires_in()
        .and_then(|life| i64::try_from(life.as_millis()).ok())
        .unwrap_or(MINIMUM_LIFE_MS);
    saved.expires_at_ms = now_ms().saturating_add(life);
}

#[derive(Deserialize)]
struct Servers {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
}

fn discover(client: &Client, tracker: &str) -> Result<Servers, TrackerError> {
    #[derive(Deserialize)]
    struct Protected {
        resource: String,
        authorization_servers: Vec<String>,
    }
    let url = safe(tracker)?;
    let mut described = url.clone();
    described.set_path(&format!(
        "/.well-known/oauth-protected-resource{}",
        url.path()
    ));
    let protected: Protected = document(client, described)?;
    if protected.resource != tracker {
        return Err(TrackerError::Refused(format!(
            "it calls itself {}; use that address",
            protected.resource
        )));
    }
    let issuer = protected
        .authorization_servers
        .into_iter()
        .next()
        .ok_or_else(|| TrackerError::Refused("it has no sign-in configured".into()))?;
    let address = safe(&format!(
        "{}/.well-known/openid-configuration",
        issuer.trim_end_matches('/')
    ))?;
    let servers: Servers = document(client, address)?;
    if servers.issuer != issuer {
        return Err(TrackerError::Refused(
            "its sign-in server has another name".into(),
        ));
    }
    safe(&servers.authorization_endpoint)?;
    safe(&servers.token_endpoint)?;
    Ok(servers)
}

fn document<T: for<'a> Deserialize<'a>>(client: &Client, url: Url) -> Result<T, TrackerError> {
    let response = send(client.get(url))?;
    if !response.status().is_success() {
        return Err(TrackerError::Unavailable(format!(
            "it answered {} when asked how to sign in",
            response.status()
        )));
    }
    read(response)
}

/// Secrets only travel encrypted, or inside this computer.
fn safe(address: &str) -> Result<Url, TrackerError> {
    let url = Url::parse(address).map_err(invalid)?;
    let local = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    if url.scheme() == "https" || (url.scheme() == "http" && local) {
        Ok(url)
    } else {
        Err(TrackerError::Refused(format!(
            "{address} does not use https"
        )))
    }
}

fn invalid(_: oauth2::url::ParseError) -> TrackerError {
    TrackerError::Refused("an address is not valid".into())
}

fn token_failure<E: std::error::Error + 'static>(
    error: RequestTokenError<E, StandardErrorResponse<BasicErrorResponseType>>,
) -> TrackerError {
    match error {
        RequestTokenError::ServerResponse(answer) => match answer.error() {
            BasicErrorResponseType::InvalidGrant => TrackerError::SignIn,
            // Only the code: the description is free text from the server.
            code => TrackerError::Refused(format!("sign-in failed with {}", code.as_ref())),
        },
        _ => TrackerError::Unavailable("the sign-in server did not answer as expected".into()),
    }
}

fn wait_for_code(listener: &TcpListener, port: u16, state: &str) -> Result<String, TrackerError> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        match listener.accept() {
            Ok((mut stream, _)) => {
                stream.set_nonblocking(false)?;
                stream.set_read_timeout(Some(Duration::from_secs(5)))?;
                let answer = request_address(&stream, port).and_then(|url| sign_in(&url, state));
                let text = match &answer {
                    Some(Ok(_)) => "Pronto. Pode fechar esta aba e voltar ao terminal.",
                    Some(Err(_)) => "O login não foi concluído. Volte ao terminal.",
                    None => "Este endereço só recebe a volta do login.",
                };
                respond(&mut stream, text);
                if let Some(answer) = answer {
                    return answer;
                }
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(50));
            }
            Err(error) => return Err(error.into()),
        }
    }
    Err(TrackerError::Refused(
        "nobody finished the sign-in in five minutes".into(),
    ))
}

fn request_address(stream: &TcpStream, port: u16) -> Option<Url> {
    let mut line = String::new();
    BufReader::new(stream.take(MAX_REQUEST_LINE))
        .read_line(&mut line)
        .ok()?;
    let target = line.strip_prefix("GET ")?.split(' ').next()?;
    Url::parse(&format!("http://127.0.0.1:{port}{target}")).ok()
}

/// None when the request is not the answer to this sign-in.
fn sign_in(url: &Url, state: &str) -> Option<Result<String, TrackerError>> {
    let value = |name: &str| {
        url.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    if url.path() != "/callback" || value("state")? != state {
        return None;
    }
    Some(
        value("code").ok_or_else(|| {
            TrackerError::Refused("the sign-in was denied or did not finish".into())
        }),
    )
}

fn respond(stream: &mut TcpStream, text: &str) {
    // The browser may already be gone, and the sign-in does not depend on it.
    let _: io::Result<()> = write!(
        stream,
        "HTTP/1.1 200 OK\r\ncontent-type: text/plain; charset=utf-8\r\ncontent-length: {}\r\n\
         cache-control: no-store\r\nreferrer-policy: no-referrer\r\nconnection: close\r\n\r\n{text}",
        text.len()
    );
}
