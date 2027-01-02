//! Reads issues from a work tracker and comments on them, as the person who signed in.
//!
//! Everything a tracker answers is data. This crate never decides to write: the caller sends a
//! comment only after the operator approved that text.

mod login;
mod saved;

pub use login::{Connection, connect};

use oauth2::reqwest::{
    StatusCode,
    blocking::{Client, RequestBuilder, Response},
    redirect::Policy,
};
use saved::{folder_lock, load, remove, save};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    fmt,
    io::Read,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const PROTOCOL: &str = "2025-11-25";
const MAX_ANSWER_BYTES: u64 = 4 * 1024 * 1024;
const MAX_PROJECT_PAGES: usize = 20;
/// A token this close to its end is renewed before it is used.
const RENEW_BEFORE_MS: i64 = 60 * 1000;

#[derive(Debug)]
pub enum TrackerError {
    /// Nobody signed in, or the sign-in ended.
    SignIn,
    /// The tracker knows the person and does not let them do this.
    Forbidden,
    /// The tracker refused, and nothing was written.
    Refused(String),
    /// It could not be reached, and nothing was written.
    Unavailable(String),
    /// The request left and no clear answer came back. It may have been written.
    Unknown,
    Storage(std::io::Error),
}

impl fmt::Display for TrackerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SignIn => formatter.write_str(
                "the tracker sign-in is missing or ended; use `carapanan tracker connect`",
            ),
            Self::Forbidden => formatter.write_str("the tracker does not let this account do that"),
            Self::Refused(reason) => write!(formatter, "the tracker refused: {reason}"),
            Self::Unavailable(reason) => write!(formatter, "the tracker is unavailable: {reason}"),
            Self::Unknown => formatter.write_str("the tracker did not confirm the change"),
            Self::Storage(error) => {
                write!(formatter, "the tracker sign-in could not be saved: {error}")
            }
        }
    }
}

impl std::error::Error for TrackerError {}

impl From<std::io::Error> for TrackerError {
    fn from(error: std::io::Error) -> Self {
        Self::Storage(error)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Project {
    pub id: String,
    #[serde(rename(deserialize = "project_key"))]
    pub key: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Issue {
    #[serde(rename(deserialize = "issue_number"))]
    pub number: i64,
    #[serde(rename(deserialize = "issue_key"))]
    pub key: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
}

/// The tracker the operator connected.
pub struct Tracker {
    data: PathBuf,
    name: String,
    url: String,
}

impl Tracker {
    /// None when no tracker is connected.
    pub fn open(data: &Path) -> Result<Option<Self>, TrackerError> {
        Ok(load(data)?.map(|saved| Self {
            data: data.to_owned(),
            name: saved.name,
            url: saved.url,
        }))
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// Forget the sign-in. False when there was none.
    pub fn disconnect(data: &Path) -> Result<bool, TrackerError> {
        let _lock = folder_lock(data)?;
        Ok(remove(data)?)
    }

    pub fn projects(&self) -> Result<Vec<Project>, TrackerError> {
        #[derive(Deserialize)]
        struct Page {
            projects: Vec<Project>,
            next_after_project_key: Option<String>,
        }
        let session = self.session()?;
        let mut projects = Vec::new();
        let mut after = None;
        for _ in 0..MAX_PROJECT_PAGES {
            let arguments = after
                .as_ref()
                .map_or_else(|| json!({}), |key| json!({ "after_project_key": key }));
            let page: Page = session.read("list_projects", arguments)?;
            projects.extend(page.projects);
            after = page.next_after_project_key;
            if after.is_none() {
                break;
            }
        }
        Ok(projects)
    }

    pub fn search(&self, project: &str, query: &str) -> Result<Vec<Issue>, TrackerError> {
        #[derive(Deserialize)]
        struct Found {
            issues: Vec<Issue>,
        }
        let arguments = json!({ "project_id": project, "query": query });
        let found: Found = self.session()?.read("search_issues", arguments)?;
        Ok(found.issues)
    }

    pub fn issue(&self, project: &str, number: i64) -> Result<Issue, TrackerError> {
        let arguments = json!({ "project_id": project, "issue_number": number });
        self.session()?.read("get_issue", arguments)
    }

    /// Comment once for each `key`, no matter how many times it is called with the same text.
    pub fn comment(
        &self,
        project: &str,
        number: i64,
        body: &str,
        key: &str,
    ) -> Result<(), TrackerError> {
        let arguments = json!({
            "project_id": project,
            "issue_number": number,
            "body": body,
            "idempotency_key": key,
        });
        self.session()?
            .call("add_comment", arguments)
            .map(|_| ())
            .map_err(|error| match error {
                // The request had already left.
                TrackerError::Unavailable(_) => TrackerError::Unknown,
                other => other,
            })
    }

    fn session(&self) -> Result<Session, TrackerError> {
        let mut session = Session {
            client: http_client()?,
            url: self.url.clone(),
            token: fresh_token(&self.data)?,
            id: None,
        };
        let opened = session.send(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": PROTOCOL,
                "capabilities": {},
                "clientInfo": { "name": "carapana", "version": "0" },
            },
        }))?;
        session.id = opened
            .headers()
            .get("mcp-session-id")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        result(&read(opened)?)?;
        session.send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))?;
        Ok(session)
    }
}

struct Session {
    client: Client,
    url: String,
    token: String,
    id: Option<String>,
}

impl Session {
    fn send(&self, message: &Value) -> Result<Response, TrackerError> {
        let mut request = self
            .client
            .post(&self.url)
            .bearer_auth(&self.token)
            .header("accept", "application/json, text/event-stream")
            .header("content-type", "application/json")
            .header("mcp-protocol-version", PROTOCOL)
            .body(message.to_string());
        if let Some(id) = &self.id {
            request = request.header("mcp-session-id", id);
        }
        let response = send(request)?;
        match response.status() {
            StatusCode::UNAUTHORIZED => Err(TrackerError::SignIn),
            StatusCode::FORBIDDEN => Err(TrackerError::Forbidden),
            status if status.is_success() => Ok(response),
            status => Err(TrackerError::Unavailable(format!("it answered {status}"))),
        }
    }

    fn call(&self, tool: &str, arguments: Value) -> Result<Value, TrackerError> {
        let response = self.send(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": tool, "arguments": arguments },
        }))?;
        let answer = read(response)?;
        let result = result(&answer)?;
        let text = result["content"][0]["text"].as_str().unwrap_or_default();
        if result["isError"] == true {
            return Err(TrackerError::Refused(text.to_owned()));
        }
        serde_json::from_str(text).map_err(unreadable)
    }

    fn read<T: DeserializeOwned>(&self, tool: &str, arguments: Value) -> Result<T, TrackerError> {
        serde_json::from_value(self.call(tool, arguments)?).map_err(unreadable)
    }
}

fn result(answer: &Value) -> Result<&Value, TrackerError> {
    /// JSON-RPC: the server failed, so it does not say whether something was written.
    const INTERNAL: i64 = -32603;
    if let Some(error) = answer.get("error") {
        let reason = error["message"].as_str().unwrap_or("no reason").to_owned();
        return Err(if error["code"] == INTERNAL {
            TrackerError::Unavailable(reason)
        } else {
            TrackerError::Refused(reason)
        });
    }
    answer
        .get("result")
        .ok_or_else(|| TrackerError::Unavailable("it answered without a result".into()))
}

fn http_client() -> Result<Client, TrackerError> {
    Client::builder()
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(unreachable_server)
}

fn send(request: RequestBuilder) -> Result<Response, TrackerError> {
    request.send().map_err(unreachable_server)
}

fn read<T: DeserializeOwned>(response: Response) -> Result<T, TrackerError> {
    let mut bytes = Vec::new();
    response
        .take(MAX_ANSWER_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|_| TrackerError::Unavailable("the answer was cut".into()))?;
    serde_json::from_slice(&bytes).map_err(unreadable)
}

fn unreachable_server(error: oauth2::reqwest::Error) -> TrackerError {
    // Its own text can carry the address with what was sent in it.
    TrackerError::Unavailable(
        if error.is_timeout() {
            "it took too long"
        } else {
            "it could not be reached"
        }
        .into(),
    )
}

fn unreadable(_: serde_json::Error) -> TrackerError {
    TrackerError::Unavailable("the answer could not be understood".into())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
        .unwrap_or(0)
}

/// The access token, renewed when needed. One process at a time: each refresh token works once, and
/// using an old one again can end the whole sign-in.
fn fresh_token(data: &Path) -> Result<String, TrackerError> {
    let _lock = folder_lock(data)?;
    let mut saved = load(data)?.ok_or(TrackerError::SignIn)?;
    if saved.expires_at_ms - RENEW_BEFORE_MS <= now_ms() {
        login::renew(&mut saved)?;
        save(data, &saved)?;
    }
    Ok(saved.access_token)
}
