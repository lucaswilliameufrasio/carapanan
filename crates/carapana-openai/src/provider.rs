use crate::ChatGptAccount;
use async_stream::stream;
use carapana_core::provider::{
    CancellationToken, ModelCapabilities, ModelDescriptor, ProviderAdapter, ProviderDescriptor,
    ProviderError, ProviderEvent, ProviderMessageRole, ProviderRemoteError, ProviderRequest,
    ProviderResponseShape, ProviderStream, VariantDescriptor,
};
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use secrecy::{ExposeSecret, SecretString};
use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const PROVIDER_ID: &str = "chatgpt";
const DEFAULT_VARIANT_ID: &str = "default";
const OFFICIAL_API_BASE: &str = "https://api.openai.com/v1/";
const MAX_API_BODY_BYTES: usize = 1024 * 1024;
const MAX_STREAM_BODY_BYTES: usize = 32 * 1024 * 1024;
const MAX_OUTPUT_TEXT_BYTES: usize = 16 * 1024 * 1024;
const MAX_ACCESS_TOKEN_BYTES: usize = 16_384;
const PRIVATE_KEY_MARKERS: [&str; 5] = [
    "-----BEGIN PRIVATE KEY-----",
    "-----BEGIN ENCRYPTED PRIVATE KEY-----",
    "-----BEGIN RSA PRIVATE KEY-----",
    "-----BEGIN EC PRIVATE KEY-----",
    "-----BEGIN OPENSSH PRIVATE KEY-----",
];

// Only exact known markers are denied; all other text remains untrusted.
fn split_checked_text(mut pending: String, delta: &str) -> Result<(String, String), ()> {
    pending.push_str(delta);
    if carapana_storage::contains_private_key_pem_marker(pending.as_bytes()) {
        return Err(());
    }
    let mut held = 0;
    for marker in PRIVATE_KEY_MARKERS {
        for length in 1..marker.len() {
            if pending.ends_with(&marker[..length]) {
                held = held.max(length);
            }
        }
    }
    let suffix = pending.split_off(pending.len() - held);
    Ok((pending, suffix))
}

// Bounded KMP state tracks the literal token across text deltas. The token is never formatted.
struct TokenTextMatcher {
    token: SecretString,
    prefixes: Vec<usize>,
    matched: usize,
}

impl TokenTextMatcher {
    fn new(token: SecretString) -> Result<Self, ()> {
        let bytes = token.expose_secret().as_bytes();
        if bytes.is_empty() || bytes.len() > MAX_ACCESS_TOKEN_BYTES {
            return Err(());
        }
        let mut prefixes = vec![0; bytes.len()];
        let mut matched = 0;
        for index in 1..bytes.len() {
            while matched > 0 && bytes[index] != bytes[matched] {
                matched = prefixes[matched - 1];
            }
            if bytes[index] == bytes[matched] {
                matched += 1;
            }
            prefixes[index] = matched;
        }
        Ok(Self {
            token,
            prefixes,
            matched: 0,
        })
    }

    fn scan(&mut self, delta: &str) -> Result<usize, ()> {
        let token = self.token.expose_secret().as_bytes();
        for &byte in delta.as_bytes() {
            while self.matched > 0 && byte != token[self.matched] {
                self.matched = self.prefixes[self.matched - 1];
            }
            if byte == token[self.matched] {
                self.matched += 1;
            }
            if self.matched == token.len() {
                return Err(());
            }
        }
        Ok(self.matched)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ChatGptModel {
    pub slug: String,
    pub display_name: String,
}

impl std::fmt::Debug for ChatGptModel {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ChatGptModel { fields: [redacted] }")
    }
}

/// ChatGPT Responses adapter. This sends only messages supplied in a provider request;
/// it does not load sessions, workspace files, tools, or queued work.
pub struct ChatGptProvider {
    client: reqwest::Client,
    access_token: SecretString,
    api_base: openidconnect::url::Url,
}

impl ChatGptProvider {
    pub fn new(account: ChatGptAccount) -> Result<Self, ProviderError> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or_default();
        if !account.plan_usage_enabled() || now >= account.expires_at_unix_seconds() {
            return Err(ProviderError::AuthenticationRequired(
                ProviderRemoteError::local(),
            ));
        }
        let access_token = SecretString::from(account.access_token().to_owned());
        Self::with_base_url(access_token, OFFICIAL_API_BASE)
    }

    fn with_base_url(access_token: SecretString, api_base: &str) -> Result<Self, ProviderError> {
        let api_base = openidconnect::url::Url::parse(api_base)
            .map_err(|_| ProviderError::InvalidResponse(ProviderRemoteError::local()))?;
        if api_base.cannot_be_a_base()
            || !matches!(api_base.scheme(), "https" | "http")
            || api_base.host_str().is_none()
            || !api_base.path().ends_with('/')
        {
            return Err(ProviderError::InvalidResponse(ProviderRemoteError::local()));
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(180))
            .build()
            .map_err(|_| ProviderError::TemporarilyUnavailable(ProviderRemoteError::local()))?;
        Ok(Self {
            client,
            access_token,
            api_base,
        })
    }

    pub async fn available_models(
        &self,
        cancellation: CancellationToken,
    ) -> Result<Vec<ChatGptModel>, ProviderError> {
        let url = self
            .api_base
            .join("models")
            .map_err(|_| ProviderError::InvalidResponse(ProviderRemoteError::local()))?;
        let request = self.authorized(self.client.get(url))?;
        let response = tokio::select! {
            biased;
            _ = cancellation.cancelled() => return Err(ProviderError::Cancelled),
            response = request.send() => response.map_err(|_| {
                ProviderError::TemporarilyUnavailable(ProviderRemoteError::local())
            })?,
        };
        let remote = remote_error_from_headers(response.status().as_u16(), response.headers());
        let retry_after = retry_after_from_headers(response.headers());
        let status = response.status();
        let access_token = self.access_token.expose_secret();
        if access_token.is_empty() || remote_metadata_contains_token(&remote, access_token) {
            return Err(ProviderError::InvalidResponse(ProviderRemoteError {
                status: Some(status.as_u16()),
                ..ProviderRemoteError::local()
            }));
        }
        let body = self.read_limited_body(response, &cancellation).await?;
        if !status.is_success() {
            let payload = serde_json::from_slice::<Value>(&body).unwrap_or(Value::Null);
            let remote = remote_with_payload(remote, &payload);
            if remote_metadata_contains_token(&remote, access_token) {
                return Err(ProviderError::InvalidResponse(ProviderRemoteError {
                    status: Some(status.as_u16()),
                    ..ProviderRemoteError::local()
                }));
            }
            return Err(classify_remote_error(remote, retry_after));
        }
        serde_json::from_slice::<UniqueJson>(&body).map_err(|_| {
            ProviderError::InvalidResponse(ProviderRemoteError {
                status: Some(status.as_u16()),
                ..ProviderRemoteError::local()
            })
        })?;
        let payload = serde_json::from_slice::<Value>(&body).map_err(|_| {
            ProviderError::InvalidResponse(ProviderRemoteError {
                status: Some(status.as_u16()),
                ..ProviderRemoteError::local()
            })
        })?;
        let models = parse_models(payload, status.as_u16())?;
        if models.iter().any(|model| {
            model.slug.contains(access_token) || model.display_name.contains(access_token)
        }) {
            return Err(ProviderError::InvalidResponse(ProviderRemoteError {
                status: Some(status.as_u16()),
                ..ProviderRemoteError::local()
            }));
        }
        Ok(models)
    }

    pub async fn catalog(
        &self,
        cancellation: CancellationToken,
    ) -> Result<ProviderDescriptor, ProviderError> {
        let models = self.available_models(cancellation).await?;
        let mut descriptors = Vec::with_capacity(models.len());
        for model in models {
            descriptors.push(ModelDescriptor {
                id: model.slug,
                variants: vec![VariantDescriptor {
                    id: DEFAULT_VARIANT_ID.to_owned(),
                    capabilities: ModelCapabilities {
                        streaming: true,
                        cancellation: true,
                        tool_calling: false,
                    },
                }],
            });
        }
        if descriptors.is_empty() {
            return Err(ProviderError::ModelUnavailable(ProviderRemoteError {
                status: Some(200),
                ..ProviderRemoteError::local()
            }));
        }
        Ok(ProviderDescriptor {
            id: PROVIDER_ID.to_owned(),
            models: descriptors,
        })
    }

    fn authorized(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<reqwest::RequestBuilder, ProviderError> {
        let token = self.access_token.expose_secret();
        let mut authorization =
            match reqwest::header::HeaderValue::from_str(&format!("Bearer {token}")) {
                Ok(value) => value,
                Err(_) => {
                    return Err(ProviderError::AuthenticationRequired(
                        ProviderRemoteError::local(),
                    ));
                }
            };
        authorization.set_sensitive(true);
        Ok(request
            .header(reqwest::header::AUTHORIZATION, authorization)
            .header(
                reqwest::header::ACCEPT,
                "application/json, text/event-stream",
            ))
    }

    async fn read_limited_body(
        &self,
        response: reqwest::Response,
        cancellation: &CancellationToken,
    ) -> Result<Vec<u8>, ProviderError> {
        let mut body = Vec::new();
        let mut chunks = response.bytes_stream();
        loop {
            let next = tokio::select! {
                biased;
                _ = cancellation.cancelled() => return Err(ProviderError::Cancelled),
                next = chunks.next() => next,
            };
            let Some(chunk) = next else {
                break;
            };
            let chunk = chunk
                .map_err(|_| ProviderError::TemporarilyUnavailable(ProviderRemoteError::local()))?;
            if body.len().saturating_add(chunk.len()) > MAX_API_BODY_BYTES {
                return Err(ProviderError::InvalidResponse(ProviderRemoteError::local()));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }

    fn response_stream(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderStream {
        let client = self.client.clone();
        let token = self.access_token.clone();
        let api_base = self.api_base.clone();
        Box::pin(stream! {
            let mut token_matcher = match TokenTextMatcher::new(token.clone()) {
                Ok(matcher) => matcher,
                Err(()) => {
                    yield Err(ProviderError::AuthenticationRequired(ProviderRemoteError::local()));
                    return;
                }
            };
            if reject_outbound_access_token(&request, &token).is_err() {
                yield Err(ProviderError::SensitiveInput);
                return;
            }
            let request_body = match response_request_body(&request) {
                Ok(body) => body,
                Err(error) => {
                    yield Err(error);
                    return;
                }
            };
            let Ok(url) = api_base.join("responses") else {
                yield Err(ProviderError::InvalidResponse(ProviderRemoteError::local()));
                return;
            };
            let mut authorization = match reqwest::header::HeaderValue::from_str(
                &format!("Bearer {}", token.expose_secret()),
            ) {
                Ok(value) => value,
                Err(_) => {
                    yield Err(ProviderError::AuthenticationRequired(ProviderRemoteError::local()));
                    return;
                }
            };
            authorization.set_sensitive(true);
            let request = client
                .post(url)
                .header(reqwest::header::AUTHORIZATION, authorization)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .header(reqwest::header::ACCEPT, "text/event-stream")
                .json(&request_body);
            let response = tokio::select! {
                biased;
                _ = cancellation.cancelled() => {
                    yield Err(ProviderError::Cancelled);
                    return;
                }
                response = request.send() => match response {
                    Ok(response) => response,
                    Err(_) => {
                        yield Err(ProviderError::TemporarilyUnavailable(ProviderRemoteError::local()));
                        return;
                    }
                }
            };
            let status = response.status();
            let remote = remote_error_from_headers(status.as_u16(), response.headers());
            if remote_metadata_contains_token(&remote, token.expose_secret()) {
                yield Err(ProviderError::InvalidResponse(ProviderRemoteError {
                    status: Some(status.as_u16()),
                    ..ProviderRemoteError::local()
                }));
                return;
            }
            if !status.is_success() {
                let retry_after = retry_after_from_headers(response.headers());
                let body = match collect_body(response, &cancellation).await {
                    Ok(body) => body,
                    Err(error) => {
                        yield Err(error);
                        return;
                    }
                };
                let payload = serde_json::from_slice::<Value>(&body).unwrap_or(Value::Null);
                let remote = remote_with_payload(remote, &payload);
                if remote_metadata_contains_token(&remote, token.expose_secret()) {
                    yield Err(ProviderError::InvalidResponse(ProviderRemoteError {
                        status: Some(status.as_u16()),
                        ..ProviderRemoteError::local()
                    }));
                    return;
                }
                yield Err(classify_remote_error(remote, retry_after));
                return;
            }

            let content_type = response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.split(';').next())
                .map(str::trim)
                .map(str::to_ascii_lowercase);
            if matches!(content_type.as_deref(), Some(value) if value != "text/event-stream") {
                yield Err(invalid_stream_response(
                    remote,
                    "client_unexpected_content_type",
                ));
                return;
            }

            let mut response_chunks = response.bytes_stream();
            let bounded_chunks = stream! {
                let mut total_bytes = 0usize;
                loop {
                    match response_chunks.next().await {
                        Some(Ok(chunk)) => {
                            total_bytes = total_bytes.saturating_add(chunk.len());
                            if total_bytes > MAX_STREAM_BODY_BYTES {
                                yield Err(std::io::Error::new(
                                    std::io::ErrorKind::InvalidData,
                                    "provider event stream exceeded its size limit",
                                ));
                                return;
                            }
                            yield Ok(chunk);
                        }
                        Some(Err(_)) => {
                            yield Err(std::io::Error::other("provider event stream transport failed"));
                            return;
                        }
                        None => break,
                    }
                }
            };
            let mut events = Box::pin(bounded_chunks.eventsource());
            let mut completed = false;
            let mut output_bytes = 0usize;
            let mut pending_text = String::new();
            loop {
                let next = tokio::select! {
                    biased;
                    _ = cancellation.cancelled() => {
                        yield Err(ProviderError::Cancelled);
                        return;
                    }
                    next = events.next() => next,
                };
                let Some(event) = next else {
                    break;
                };
                let event = match event {
                    Ok(event) => event,
                    Err(eventsource_stream::EventStreamError::Transport(error))
                        if error.kind() == std::io::ErrorKind::InvalidData =>
                    {
                        yield Err(invalid_stream_response(
                            remote.clone(),
                            "client_invalid_event_stream",
                        ));
                        return;
                    }
                    Err(eventsource_stream::EventStreamError::Transport(_)) => {
                        yield Err(ProviderError::TemporarilyUnavailable(remote.clone()));
                        return;
                    }
                    Err(_) => {
                        yield Err(invalid_stream_response(
                            remote.clone(),
                            "client_malformed_event_stream",
                        ));
                        return;
                    }
                };
                if serde_json::from_str::<UniqueJson>(&event.data).is_err() {
                    yield Err(invalid_stream_response(
                        remote.clone(),
                        "client_invalid_event_json",
                    ));
                    return;
                }
                let payload = match serde_json::from_str::<Value>(&event.data) {
                    Ok(payload) => payload,
                    Err(_) => {
                        yield Err(invalid_stream_response(
                            remote.clone(),
                            "client_invalid_event_json",
                        ));
                        return;
                    }
                };
                let payload_type = match payload.get("type") {
                    Some(Value::String(value)) => Some(value.as_str()),
                    Some(_) => {
                        yield Err(invalid_stream_response(remote.clone(), "client_invalid_event_type"));
                        return;
                    }
                    None => None,
                };
                if let Some(payload_type) = payload_type
                    && !event.event.is_empty()
                    && event.event != "message"
                    && event.event != payload_type
                {
                    yield Err(invalid_stream_response(remote.clone(), "client_conflicting_event_type"));
                    return;
                }
                let event_type = payload_type.unwrap_or(event.event.as_str());
                match event_type {
                    "response.output_text.delta" => {
                        let Some(delta) = payload.get("delta").and_then(Value::as_str) else {
                            yield Err(invalid_stream_response(
                                remote.clone(),
                                "client_invalid_text_delta",
                            ));
                            return;
                        };
                        output_bytes = output_bytes.saturating_add(delta.len());
                        if output_bytes > MAX_OUTPUT_TEXT_BYTES {
                            yield Err(ProviderError::InvalidResponse(ProviderRemoteError {
                                status: Some(status.as_u16()),
                                code: Some("response_too_large".to_owned()),
                                request_id: remote.request_id.clone(),
                                ..ProviderRemoteError::local()
                            }));
                            return;
                        }
                        let token_held = match token_matcher.scan(delta) {
                            Ok(length) => length,
                            Err(()) => {
                                yield Err(invalid_stream_response(remote.clone(), "client_sensitive_output"));
                                return;
                            }
                        };
                        let (mut safe, mut held) = match split_checked_text(std::mem::take(&mut pending_text), delta) {
                            Ok(parts) => parts,
                            Err(()) => {
                                yield Err(invalid_stream_response(remote.clone(), "client_sensitive_output"));
                                return;
                            }
                        };
                        if token_held > held.len() {
                            let Some(split) = safe.len().checked_sub(token_held - held.len()) else {
                                yield Err(invalid_stream_response(remote.clone(), "client_sensitive_output"));
                                return;
                            };
                            if !safe.is_char_boundary(split) {
                                yield Err(invalid_stream_response(remote.clone(), "client_sensitive_output"));
                                return;
                            }
                            let mut suffix = safe.split_off(split);
                            suffix.push_str(&held);
                            held = suffix;
                        }
                        pending_text = held;
                        if !safe.is_empty() {
                            yield Ok(ProviderEvent::TextDelta(safe));
                        }
                    }
                    "response.output_item.done" => {
                        match parse_tool_call(&payload) {
                            Ok(Some(event)) if pending_text.is_empty() => {
                                if tool_event_contains_token(&event, token.expose_secret()) {
                                    yield Err(invalid_stream_response(remote.clone(), "client_sensitive_output"));
                                    return;
                                }
                                yield Ok(event);
                            }
                            Ok(Some(_)) => {
                                yield Err(invalid_stream_response(remote.clone(), "client_ambiguous_text_before_tool"));
                                return;
                            }
                            Ok(None) => {}
                            Err(()) => {
                                yield Err(invalid_stream_response(
                                    remote.clone(),
                                    "client_invalid_tool_event",
                                ));
                                return;
                            }
                        }
                    }
                    "response.failed" | "error" => {
                        let details = remote_with_payload(remote.clone(), &payload);
                        if remote_metadata_contains_token(&details, token.expose_secret()) {
                            yield Err(ProviderError::InvalidResponse(ProviderRemoteError {
                                status: Some(status.as_u16()),
                                ..ProviderRemoteError::local()
                            }));
                            return;
                        }
                        yield Err(classify_remote_error(
                            details,
                            None,
                        ));
                        return;
                    }
                    "response.incomplete" => {
                        yield Err(ProviderError::InvalidResponse(
                            remote_with_code(remote.clone(), Some("response_incomplete".to_owned())),
                        ));
                        return;
                    }
                    "response.completed" => {
                        if payload.pointer("/response/status").and_then(Value::as_str) != Some("completed") {
                            yield Err(invalid_stream_response(
                                remote.clone(),
                                "client_invalid_completion_status",
                            ));
                            return;
                        }
                        if token_matcher.matched > 0 || pending_text.len() >= "-----BEGIN ".len() {
                            yield Err(invalid_stream_response(remote.clone(), "client_sensitive_output"));
                            return;
                        }
                        if !pending_text.is_empty() {
                            yield Ok(ProviderEvent::TextDelta(std::mem::take(&mut pending_text)));
                        }
                        completed = true;
                        break;
                    }
                    _ => {}
                }
            }
            if !completed {
                yield Err(ProviderError::TemporarilyUnavailable(
                    remote_with_code(remote, Some("stream_interrupted".to_owned())),
                ));
            }
        })
    }
}

impl ProviderAdapter for ChatGptProvider {
    fn stream(&self, request: ProviderRequest, cancellation: CancellationToken) -> ProviderStream {
        self.response_stream(request, cancellation)
    }
}

// The request groups system instructions separately from user/assistant input. Inspect both that
// grouping and the original message order, without assembling or logging the credential.
fn reject_outbound_access_token(request: &ProviderRequest, token: &SecretString) -> Result<(), ()> {
    let token_text = token.expose_secret();
    if token_text.is_empty() || request.selection.model.contains(token_text) {
        return Err(());
    }
    let mut original = TokenTextMatcher::new(token.clone())?;
    let mut system = TokenTextMatcher::new(token.clone())?;
    let mut input = TokenTextMatcher::new(token.clone())?;
    for message in &request.messages {
        original.scan(&message.content)?;
        match message.role {
            ProviderMessageRole::System => {
                system.scan(&message.content)?;
            }
            ProviderMessageRole::User | ProviderMessageRole::Assistant => {
                input.scan(&message.content)?;
            }
        }
    }
    Ok(())
}

fn response_request_body(request: &ProviderRequest) -> Result<Value, ProviderError> {
    if request.selection.provider != PROVIDER_ID
        || request.selection.variant != DEFAULT_VARIANT_ID
        || request.selection.model.trim().is_empty()
        || request.selection.model.len() > 200
    {
        return Err(ProviderError::ModelUnavailable(ProviderRemoteError::local()));
    }
    if carapana_storage::contains_private_key_pem_marker(request.selection.model.as_bytes()) {
        return Err(ProviderError::SensitiveInput);
    }
    let mut instructions: Vec<&str> = Vec::new();
    let mut input = Vec::new();
    let mut marker_prefix = String::new();
    let mut system_prefix = String::new();
    let mut input_prefix = String::new();
    for message in &request.messages {
        let (_, pending) = split_checked_text(marker_prefix, &message.content)
            .map_err(|()| ProviderError::SensitiveInput)?;
        marker_prefix = pending;
        let group_prefix = match message.role {
            ProviderMessageRole::System => &mut system_prefix,
            ProviderMessageRole::User | ProviderMessageRole::Assistant => &mut input_prefix,
        };
        let (_, pending) = split_checked_text(std::mem::take(group_prefix), &message.content)
            .map_err(|()| ProviderError::SensitiveInput)?;
        *group_prefix = pending;
        match message.role {
            ProviderMessageRole::System => instructions.push(message.content.as_str()),
            ProviderMessageRole::User => input.push(json!({
                "role": "user",
                "content": message.content,
            })),
            ProviderMessageRole::Assistant => input.push(json!({
                "role": "assistant",
                "content": message.content,
            })),
        }
    }
    if [marker_prefix, system_prefix, input_prefix]
        .iter()
        .any(|prefix| prefix.len() >= "-----BEGIN ".len())
    {
        return Err(ProviderError::SensitiveInput);
    }
    if input.is_empty() {
        return Err(ProviderError::InvalidResponse(ProviderRemoteError::local()));
    }
    let mut body = json!({
        "model": request.selection.model,
        "input": input,
        "store": false,
        "stream": true,
    });
    if !instructions.is_empty() {
        body["instructions"] = Value::String(instructions.join("\n\n"));
    }
    Ok(body)
}

fn parse_models(payload: Value, status: u16) -> Result<Vec<ChatGptModel>, ProviderError> {
    let Some(models) = payload.get("models").and_then(Value::as_array) else {
        return Err(ProviderError::InvalidResponse(ProviderRemoteError {
            status: Some(status),
            ..ProviderRemoteError::local()
        }));
    };
    let mut result = Vec::new();
    let mut seen = BTreeSet::new();
    for model in models {
        if model.get("visibility").and_then(Value::as_str) != Some("list") {
            continue;
        }
        let Some(slug) = model.get("slug").and_then(Value::as_str) else {
            return Err(ProviderError::InvalidResponse(ProviderRemoteError {
                status: Some(status),
                ..ProviderRemoteError::local()
            }));
        };
        let Some(display_name) = model.get("display_name").and_then(Value::as_str) else {
            return Err(ProviderError::InvalidResponse(ProviderRemoteError {
                status: Some(status),
                ..ProviderRemoteError::local()
            }));
        };
        if slug.trim().is_empty()
            || slug.len() > 200
            || carapana_storage::contains_private_key_pem_marker(slug.as_bytes())
            || !slug.bytes().all(|byte| byte.is_ascii_graphic())
            || display_name.trim().is_empty()
            || display_name.len() > 200
            || carapana_storage::contains_private_key_pem_marker(display_name.as_bytes())
            || display_name.chars().any(|character| {
                character.is_control()
                    || matches!(character as u32, 0x061c | 0x200e..=0x200f | 0x202a..=0x202e | 0x2066..=0x2069)
            })
            || !seen.insert(slug.to_owned())
        {
            return Err(ProviderError::InvalidResponse(ProviderRemoteError {
                status: Some(status),
                ..ProviderRemoteError::local()
            }));
        }
        result.push(ChatGptModel {
            slug: slug.to_owned(),
            display_name: display_name.to_owned(),
        });
    }
    Ok(result)
}

fn parse_tool_call(payload: &Value) -> Result<Option<ProviderEvent>, ()> {
    let Some(item) = payload.get("item") else {
        return Ok(None);
    };
    if item.get("type").and_then(Value::as_str) != Some("function_call") {
        return Ok(None);
    }
    let id = item
        .get("call_id")
        .or_else(|| item.get("id"))
        .and_then(Value::as_str)
        .ok_or(())?;
    let name = item.get("name").and_then(Value::as_str).ok_or(())?;
    let arguments_json = item.get("arguments").and_then(Value::as_str).ok_or(())?;
    if id.is_empty()
        || id.len() > 256
        || name.is_empty()
        || name.len() > 256
        || arguments_json.is_empty()
        || arguments_json.len() > 64 * 1024
    {
        return Err(());
    }
    for field in [id, name, arguments_json] {
        if carapana_storage::contains_private_key_pem_marker(field.as_bytes()) {
            return Err(());
        }
    }
    let _: UniqueJson = serde_json::from_str(arguments_json).map_err(|_| ())?;
    let decoded: Value = serde_json::from_str(arguments_json).map_err(|_| ())?;
    if json_contains_private_key_marker(&decoded) {
        return Err(());
    }
    Ok(Some(ProviderEvent::ToolCallRequested {
        id: id.to_owned(),
        name: name.to_owned(),
        arguments_json: arguments_json.to_owned(),
    }))
}

// Inspect the already validated bounded argument JSON one additional time so escaped token bytes
// in JSON keys or values are caught. This does not recursively decode JSON embedded in strings.
fn tool_event_contains_token(event: &ProviderEvent, token: &str) -> bool {
    let ProviderEvent::ToolCallRequested {
        id,
        name,
        arguments_json,
    } = event
    else {
        return true;
    };
    if token.is_empty()
        || [id, name, arguments_json]
            .iter()
            .any(|value| value.contains(token))
    {
        return true;
    }
    match serde_json::from_str::<Value>(arguments_json) {
        Ok(value) => json_contains_token(&value, token),
        Err(_) => true,
    }
}

fn json_contains_token(value: &Value, token: &str) -> bool {
    match value {
        Value::String(text) => text.contains(token),
        Value::Array(items) => items.iter().any(|item| json_contains_token(item, token)),
        Value::Object(items) => items
            .iter()
            .any(|(key, value)| key.contains(token) || json_contains_token(value, token)),
        _ => false,
    }
}

// Validate uniqueness before Value parsing can discard an earlier duplicate key.
struct UniqueJson;

impl<'de> Deserialize<'de> for UniqueJson {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct UniqueVisitor;

        impl<'de> Visitor<'de> for UniqueVisitor {
            type Value = UniqueJson;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("JSON without duplicate object keys")
            }

            fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(UniqueJson)
            }
            fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(UniqueJson)
            }
            fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(UniqueJson)
            }
            fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(UniqueJson)
            }
            fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(UniqueJson)
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(UniqueJson)
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<UniqueJson>()?.is_some() {}
                Ok(UniqueJson)
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut keys = BTreeSet::new();
                while let Some(key) = map.next_key::<String>()? {
                    if !keys.insert(key) {
                        return Err(serde::de::Error::custom("duplicate JSON object key"));
                    }
                    map.next_value::<UniqueJson>()?;
                }
                Ok(UniqueJson)
            }
        }

        deserializer.deserialize_any(UniqueVisitor)
    }
}

// Inspect one layer of JSON arguments, including object keys. Nested JSON encoded in strings and
// JSON encoded in strings remains untrusted and requires independent validation before execution.
fn json_contains_private_key_marker(value: &Value) -> bool {
    match value {
        Value::String(text) => carapana_storage::contains_private_key_pem_marker(text.as_bytes()),
        Value::Array(items) => items.iter().any(json_contains_private_key_marker),
        Value::Object(items) => items.iter().any(|(key, value)| {
            carapana_storage::contains_private_key_pem_marker(key.as_bytes())
                || json_contains_private_key_marker(value)
        }),
        _ => false,
    }
}

fn remote_metadata_contains_token(remote: &ProviderRemoteError, token: &str) -> bool {
    [&remote.code, &remote.parameter, &remote.request_id]
        .into_iter()
        .flatten()
        .any(|value| value.contains(token))
}

fn remote_error_from_headers(
    status: u16,
    headers: &reqwest::header::HeaderMap,
) -> ProviderRemoteError {
    ProviderRemoteError {
        status: Some(status),
        code: None,
        parameter: None,
        request_id: headers
            .get("x-request-id")
            .and_then(|value| value.to_str().ok())
            .filter(|value| value.len() <= 200 && value.bytes().all(|byte| byte.is_ascii_graphic()))
            .map(str::to_owned),
        response_shape: None,
    }
}

fn remote_with_code(mut remote: ProviderRemoteError, code: Option<String>) -> ProviderRemoteError {
    remote.code = code;
    remote
}

fn invalid_stream_response(remote: ProviderRemoteError, code: &str) -> ProviderError {
    ProviderError::InvalidResponse(remote_with_code(remote, Some(code.to_owned())))
}

fn remote_with_payload(mut remote: ProviderRemoteError, payload: &Value) -> ProviderRemoteError {
    remote.code = extract_error_code(payload);
    remote.parameter = payload
        .pointer("/error/param")
        .and_then(Value::as_str)
        .or_else(|| {
            payload
                .pointer("/response/error/param")
                .and_then(Value::as_str)
        })
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 128
                && value.bytes().all(|byte| byte.is_ascii_graphic())
        })
        .map(str::to_owned);
    remote.response_shape = Some(
        if payload.get("error").is_some() || payload.pointer("/response/error").is_some() {
            ProviderResponseShape::ErrorObject
        } else if payload.get("detail").is_some() {
            ProviderResponseShape::Detail
        } else if payload.is_null() {
            ProviderResponseShape::Empty
        } else {
            ProviderResponseShape::Other
        },
    );
    remote
}

fn extract_error_code(payload: &Value) -> Option<String> {
    let code = payload
        .pointer("/error/code")
        .and_then(Value::as_str)
        .or_else(|| {
            payload
                .pointer("/response/error/code")
                .and_then(Value::as_str)
        })
        .or_else(|| payload.pointer("/error").and_then(Value::as_str))?;
    if code.is_empty()
        || code.len() > 128
        || !code
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        return None;
    }
    Some(code.to_owned())
}

fn retry_after_from_headers(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .map(Duration::from_secs)
}

fn classify_remote_error(
    remote: ProviderRemoteError,
    retry_after: Option<Duration>,
) -> ProviderError {
    match (remote.status, remote.code.as_deref()) {
        (Some(401), _) => ProviderError::AuthenticationRequired(remote),
        (Some(404), _) | (_, Some("model_not_found" | "model_unavailable")) => {
            ProviderError::ModelUnavailable(remote)
        }
        (Some(429), _) | (_, Some("subscription_sharing_usage_limit_exceeded")) => {
            ProviderError::RateLimited {
                retry_after,
                remote,
            }
        }
        (Some(status), _) if status >= 500 => ProviderError::TemporarilyUnavailable(remote),
        _ => ProviderError::RemoteRejected(remote),
    }
}

async fn collect_body(
    response: reqwest::Response,
    cancellation: &CancellationToken,
) -> Result<Vec<u8>, ProviderError> {
    let mut body = Vec::new();
    let mut chunks = response.bytes_stream();
    loop {
        let next = tokio::select! {
            biased;
            _ = cancellation.cancelled() => return Err(ProviderError::Cancelled),
            next = chunks.next() => next,
        };
        let Some(chunk) = next else {
            break;
        };
        let chunk = chunk
            .map_err(|_| ProviderError::TemporarilyUnavailable(ProviderRemoteError::local()))?;
        if body.len().saturating_add(chunk.len()) > MAX_API_BODY_BYTES {
            return Err(ProviderError::InvalidResponse(ProviderRemoteError::local()));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::{
        ChatGptModel, ChatGptProvider, parse_models, parse_tool_call, remote_with_payload,
        response_request_body,
    };
    use crate::{ChatGptAccount, account::ChatGptAccountData};
    use carapana_core::provider::{
        CancellationToken, ModelCapabilities, ProviderAdapter, ProviderError, ProviderEvent,
        ProviderMessage, ProviderMessageRole, ProviderRemoteError, ProviderRequest,
        ProviderResponseShape, ResolvedModelSelection,
    };
    use futures_util::StreamExt;
    use secrecy::SecretString;
    use std::time::Duration;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
        task::JoinHandle,
    };

    fn request() -> ProviderRequest {
        ProviderRequest {
            selection: ResolvedModelSelection {
                provider: "chatgpt".to_owned(),
                model: "gpt-test-model".to_owned(),
                variant: "default".to_owned(),
                capabilities: ModelCapabilities {
                    streaming: true,
                    cancellation: true,
                    tool_calling: false,
                },
            },
            messages: vec![
                ProviderMessage {
                    role: ProviderMessageRole::System,
                    content: "Synthetic instruction".to_owned(),
                },
                ProviderMessage {
                    role: ProviderMessageRole::User,
                    content: "Synthetic smoke prompt".to_owned(),
                },
                ProviderMessage {
                    role: ProviderMessageRole::Assistant,
                    content: "Synthetic prior response".to_owned(),
                },
            ],
        }
    }

    fn provider(api_base: &str) -> ChatGptProvider {
        ChatGptProvider::with_base_url(
            SecretString::from("synthetic-test-access-token".to_owned()),
            api_base,
        )
        .unwrap()
    }

    #[tokio::test]
    async fn outbound_access_token_in_model_or_messages_never_opens_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let adapter = provider(&format!("http://{}/v1/", listener.local_addr().unwrap()));
        let token = "synthetic-test-access-token";
        for field in 0..4 {
            let mut candidate = request();
            if field == 3 {
                candidate.selection.model = token.into();
            } else {
                candidate.messages[field].content = format!("before {token} after");
            }
            let mut events = adapter.stream(candidate, CancellationToken::new());
            assert_eq!(
                tokio::time::timeout(Duration::from_millis(500), events.next())
                    .await
                    .unwrap(),
                Some(Err(ProviderError::SensitiveInput))
            );
            assert!(events.next().await.is_none());
        }
        for split in 1..token.len() {
            let mut original_order = request();
            original_order.messages[0].role = ProviderMessageRole::System;
            original_order.messages[0].content = token[..split].into();
            original_order.messages[1].role = ProviderMessageRole::User;
            original_order.messages[1].content = token[split..].into();
            let mut events = adapter.stream(original_order, CancellationToken::new());
            assert_eq!(
                tokio::time::timeout(Duration::from_millis(500), events.next())
                    .await
                    .unwrap(),
                Some(Err(ProviderError::SensitiveInput))
            );
            assert!(events.next().await.is_none());
            for system_group in [false, true] {
                let mut candidate = request();
                candidate.messages[0].role = if system_group {
                    ProviderMessageRole::System
                } else {
                    ProviderMessageRole::User
                };
                candidate.messages[0].content = token[..split].into();
                candidate.messages[1].role = if system_group {
                    ProviderMessageRole::User
                } else {
                    ProviderMessageRole::System
                };
                candidate.messages[1].content = "unrelated".into();
                candidate.messages[2].role = if system_group {
                    ProviderMessageRole::System
                } else {
                    ProviderMessageRole::Assistant
                };
                candidate.messages[2].content = token[split..].into();
                let mut events = adapter.stream(candidate, CancellationToken::new());
                assert_eq!(
                    tokio::time::timeout(Duration::from_millis(500), events.next())
                        .await
                        .unwrap(),
                    Some(Err(ProviderError::SensitiveInput))
                );
                assert!(events.next().await.is_none());
            }
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err()
        );
        let mut benign = request();
        benign.messages[0].content = "synthetic-".into();
        assert!(
            super::reject_outbound_access_token(&benign, &SecretString::from(token.to_owned()))
                .is_ok()
        );
    }

    #[tokio::test]
    async fn model_debug_redacts_provider_metadata() {
        let model = super::ChatGptModel {
            slug: "synthetic-private-slug".into(),
            display_name: "synthetic-private-name".into(),
        };
        let debug = format!("{model:?}");
        assert!(!debug.contains("synthetic-private"));
        assert_eq!(model.slug, "synthetic-private-slug");
        assert_eq!(model.display_name, "synthetic-private-name");
    }

    #[tokio::test]
    async fn private_key_markers_in_outbound_fields_never_open_a_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let adapter = provider(&format!("http://{}/v1/", listener.local_addr().unwrap()));
        for kind in ["", "ENCRYPTED ", "RSA ", "EC ", "OPENSSH "] {
            let marker = format!("-----BEGIN {kind}PRIVATE KEY-----");
            for index in 0..4 {
                let mut candidate = request();
                if index == 3 {
                    candidate.selection.model = marker.clone();
                } else {
                    candidate.messages[index].content = marker.clone();
                }
                let mut events = adapter.stream(candidate, CancellationToken::new());
                assert_eq!(
                    events.next().await,
                    Some(Err(ProviderError::SensitiveInput))
                );
                assert!(events.next().await.is_none());
            }
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn private_key_markers_split_across_messages_never_open_a_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let adapter = provider(&format!("http://{}/v1/", listener.local_addr().unwrap()));
        for marker in super::PRIVATE_KEY_MARKERS {
            for split in 1..marker.len() {
                let mut candidate = request();
                candidate.messages[0].content = marker[..split].into();
                candidate.messages[1].content.clear();
                candidate.messages[2].content = marker[split..].into();
                let mut events = adapter.stream(candidate, CancellationToken::new());
                assert_eq!(
                    tokio::time::timeout(Duration::from_millis(500), events.next())
                        .await
                        .unwrap(),
                    Some(Err(ProviderError::SensitiveInput))
                );
                assert!(events.next().await.is_none());
            }
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn reordered_provider_input_cannot_hide_split_key_marker() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let adapter = provider(&format!("http://{}/v1/", listener.local_addr().unwrap()));
        for marker in super::PRIVATE_KEY_MARKERS {
            for split in 1..marker.len() {
                for system_group in [false, true] {
                    let mut candidate = request();
                    candidate.messages[0].role = if system_group {
                        ProviderMessageRole::System
                    } else {
                        ProviderMessageRole::User
                    };
                    candidate.messages[0].content = marker[..split].into();
                    candidate.messages[1].role = if system_group {
                        ProviderMessageRole::User
                    } else {
                        ProviderMessageRole::System
                    };
                    candidate.messages[1].content = "interleaved benign system text".into();
                    candidate.messages[2].role = if system_group {
                        ProviderMessageRole::System
                    } else {
                        ProviderMessageRole::Assistant
                    };
                    candidate.messages[2].content = marker[split..].into();
                    let mut events = adapter.stream(candidate, CancellationToken::new());
                    assert_eq!(
                        tokio::time::timeout(Duration::from_millis(500), events.next())
                            .await
                            .unwrap(),
                        Some(Err(ProviderError::SensitiveInput))
                    );
                    assert!(events.next().await.is_none());
                }
            }
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn incomplete_private_key_marker_at_end_of_input_never_opens_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let adapter = provider(&format!("http://{}/v1/", listener.local_addr().unwrap()));
        for marker in super::PRIVATE_KEY_MARKERS {
            for end in "-----BEGIN ".len()..marker.len() {
                let mut candidate = request();
                candidate.messages[2].content = marker[..end].to_owned();
                let mut events = adapter.stream(candidate, CancellationToken::new());
                assert_eq!(
                    tokio::time::timeout(Duration::from_millis(500), events.next())
                        .await
                        .unwrap(),
                    Some(Err(ProviderError::SensitiveInput))
                );
                assert!(events.next().await.is_none());
            }
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err()
        );
        let mut benign = request();
        benign.messages[2].content = "-----BEGIN PUBLIC KEY-----".to_owned();
        assert!(super::response_request_body(&benign).is_ok());
    }

    #[test]
    fn provider_refuses_inference_without_direct_scope_or_with_expired_access() {
        let no_scope = ChatGptAccount::new(ChatGptAccountData {
            client_id: "oaiapp_test".to_owned(),
            subject: "synthetic-subject".to_owned(),
            email: None,
            scopes: vec!["openid".to_owned()],
            access_token: "synthetic-token".to_owned(),
            refresh_token: Some("synthetic-refresh".to_owned()),
            id_token: "synthetic-id-token".to_owned(),
            expires_at_unix_seconds: u64::MAX,
        });
        let expired = ChatGptAccount::new(ChatGptAccountData {
            client_id: "oaiapp_test".to_owned(),
            subject: "synthetic-subject".to_owned(),
            email: None,
            scopes: vec!["chatgpt.tokens.use.direct".to_owned()],
            access_token: "synthetic-token".to_owned(),
            refresh_token: Some("synthetic-refresh".to_owned()),
            id_token: "synthetic-id-token".to_owned(),
            expires_at_unix_seconds: 1,
        });

        assert!(matches!(
            ChatGptProvider::new(no_scope),
            Err(ProviderError::AuthenticationRequired(_))
        ));
        assert!(matches!(
            ChatGptProvider::new(expired),
            Err(ProviderError::AuthenticationRequired(_))
        ));
    }

    #[test]
    fn response_request_uses_supported_fields_and_keeps_tool_requests_outbound_disabled() {
        let body = response_request_body(&request()).unwrap();

        assert_eq!(body["model"], "gpt-test-model");
        assert_eq!(body["instructions"], "Synthetic instruction");
        assert_eq!(body["input"][0]["role"], "user");
        assert_eq!(body["input"][0]["content"], "Synthetic smoke prompt");
        assert_eq!(body["input"][1]["role"], "assistant");
        assert_eq!(body["store"], false);
        assert_eq!(body["stream"], true);
        assert!(body.get("tools").is_none());
        assert!(body.get("previous_response_id").is_none());
        assert!(body.get("temperature").is_none());
    }

    #[test]
    fn model_catalog_only_exposes_list_visibility_and_preserves_order() {
        let payload = serde_json::json!({
            "models": [
                {"slug": "model-b", "display_name": "Model B", "visibility": "list"},
                {"slug": "hidden-model", "display_name": "Hidden", "visibility": "hidden"},
                {"slug": "model-a", "display_name": "Model A", "visibility": "list"}
            ]
        });

        assert_eq!(
            parse_models(payload, 200).unwrap(),
            vec![
                ChatGptModel {
                    slug: "model-b".to_owned(),
                    display_name: "Model B".to_owned(),
                },
                ChatGptModel {
                    slug: "model-a".to_owned(),
                    display_name: "Model A".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn malformed_listed_model_is_rejected_instead_of_silently_skipped() {
        let payload = serde_json::json!({
            "models": [{"slug": "model-without-name", "visibility": "list"}]
        });

        assert!(matches!(
            parse_models(payload, 200),
            Err(ProviderError::InvalidResponse(ProviderRemoteError {
                status: Some(200),
                ..
            }))
        ));
    }

    #[test]
    fn model_catalog_rejects_bidirectional_controls_in_display_names() {
        let payload = serde_json::json!({
            "models": [{"slug": "model-test", "display_name": "Model\u{202e}spoof", "visibility": "list"}]
        });
        assert!(matches!(
            parse_models(payload, 200),
            Err(ProviderError::InvalidResponse(_))
        ));
    }

    #[tokio::test]
    async fn access_token_in_tool_call_fields_is_not_delivered() {
        for body in [
            concat!(
                r#"data: {"type":"response.output_item.done","item":{"type":"function_call","call_id":"synthetic-test-access-token","name":"read","arguments":"{}"}}"#,
                "\n\n"
            ),
            concat!(
                r#"data: {"type":"response.output_item.done","item":{"type":"function_call","call_id":"id","name":"synthetic-test-access-token","arguments":"{}"}}"#,
                "\n\n"
            ),
            concat!(
                r#"data: {"type":"response.output_item.done","item":{"type":"function_call","call_id":"id","name":"read","arguments":"{\"value\":\"synthetic-test-access-token\"}"}}"#,
                "\n\n"
            ),
            concat!(
                r#"data: {"type":"response.output_item.done","item":{"type":"function_call","call_id":"id","name":"read","arguments":"{\"value\":\"synthetic-test-access-\\u0074oken\"}"}}"#,
                "\n\n"
            ),
            concat!(
                r#"data: {"type":"response.output_item.done","item":{"type":"function_call","call_id":"id","name":"read","arguments":"{\"synthetic-test-access-\\u0074oken\":true}"}}"#,
                "\n\n"
            ),
            concat!(
                r#"data: {"type":"response.output_item.done","item":{"type":"function_call","id":"synthetic-test-access-token","name":"read","arguments":"{}"}}"#,
                "\n\n"
            ),
            concat!(
                r#"data: {"type":"response.output_item.done","item":{"type":"function_call","call_id":"id","name":"read","arguments":"{\"nested\":[{\"value\":\"synthetic-test-access-\\u0074oken\"}]}"}}"#,
                "\n\n"
            ),
        ] {
            let (base_url, server) =
                spawn_server("200 OK", "Content-Type: text/event-stream\r\n", body).await;
            let adapter = provider(&base_url);
            let mut events = adapter.stream(request(), CancellationToken::new());
            assert!(matches!(
                events.next().await,
                Some(Err(ProviderError::InvalidResponse(_)))
            ));
            assert!(events.next().await.is_none());
            let _ = server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn private_key_marker_in_tool_event_is_not_delivered_to_consumer() {
        let body = concat!(
            "data: {\"type\":\"response.output_item.done\",\"item\":{",
            "\"type\":\"function_call\",\"call_id\":\"call\",\"name\":\"test\",",
            "\"arguments\":\"-----BEGIN PRIVATE KEY-----\"}}\n\n"
        );
        let (base_url, server) =
            spawn_server("200 OK", "Content-Type: text/event-stream\r\n", body).await;
        let adapter = provider(&base_url);
        let mut events = adapter.stream(request(), CancellationToken::new());
        let error = events.next().await.unwrap().unwrap_err();
        assert!(matches!(error, ProviderError::InvalidResponse(_)));
        assert!(!format!("{error:?}").contains("-----BEGIN"));
        assert!(events.next().await.is_none());
        let _ = server.await.unwrap();
    }

    #[tokio::test]
    async fn split_access_token_is_not_emitted_in_text_deltas() {
        let body = concat!(
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"safe synthetic-\"}\n\n",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"\\u0074est-access-token\"}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n"
        );
        let (base_url, server) =
            spawn_server("200 OK", "Content-Type: text/event-stream\r\n", body).await;
        let adapter = provider(&base_url);
        let mut events = adapter.stream(request(), CancellationToken::new());
        assert_eq!(
            events.next().await,
            Some(Ok(ProviderEvent::TextDelta("safe ".into())))
        );
        assert!(matches!(
            events.next().await,
            Some(Err(ProviderError::InvalidResponse(_)))
        ));
        assert!(events.next().await.is_none());
        let _ = server.await.unwrap();
    }

    #[test]
    fn token_matcher_handles_every_split_and_overlapping_prefixes() {
        let token = "synthetic-test-access-token";
        for split in 1..token.len() {
            let mut matcher =
                super::TokenTextMatcher::new(SecretString::from(token.to_owned())).unwrap();
            assert_eq!(matcher.scan(&token[..split]), Ok(split));
            assert_eq!(matcher.scan(&token[split..]), Err(()));
        }
        let mut matcher =
            super::TokenTextMatcher::new(SecretString::from("ababac".to_owned())).unwrap();
        assert_eq!(matcher.scan("ababab"), Ok(4));
        assert_eq!(matcher.scan("ac"), Err(()));
        let mut unicode =
            super::TokenTextMatcher::new(SecretString::from("ééx".to_owned())).unwrap();
        assert_eq!(unicode.scan("é"), Ok("é".len()));
        assert_eq!(unicode.scan("éx"), Err(()));
        assert!(super::TokenTextMatcher::new(SecretString::from(String::new())).is_err());
        assert!(
            super::TokenTextMatcher::new(SecretString::from(
                "x".repeat(super::MAX_ACCESS_TOKEN_BYTES + 1)
            ))
            .is_err()
        );
    }

    #[tokio::test]
    async fn incomplete_access_token_is_not_emitted_on_completion() {
        let body = concat!(
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"safe synthetic-\"}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n"
        );
        let (base_url, server) =
            spawn_server("200 OK", "Content-Type: text/event-stream\r\n", body).await;
        let adapter = provider(&base_url);
        let mut events = adapter.stream(request(), CancellationToken::new());
        assert_eq!(
            events.next().await,
            Some(Ok(ProviderEvent::TextDelta("safe ".into())))
        );
        assert!(matches!(
            events.next().await,
            Some(Err(ProviderError::InvalidResponse(_)))
        ));
        assert!(events.next().await.is_none());
        let _ = server.await.unwrap();
    }

    #[tokio::test]
    async fn benign_token_prefix_is_released_after_mismatch() {
        let body = concat!(
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"olá synthe\"}\n\n",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"sis!\"}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n"
        );
        let (base_url, server) =
            spawn_server("200 OK", "Content-Type: text/event-stream\r\n", body).await;
        let adapter = provider(&base_url);
        let mut events = adapter.stream(request(), CancellationToken::new());
        assert_eq!(
            events.next().await,
            Some(Ok(ProviderEvent::TextDelta("olá ".into())))
        );
        assert_eq!(
            events.next().await,
            Some(Ok(ProviderEvent::TextDelta("synthesis!".into())))
        );
        assert!(events.next().await.is_none());
        let _ = server.await.unwrap();
    }

    #[tokio::test]
    async fn split_private_key_marker_is_not_emitted_in_text_deltas() {
        let body = concat!(
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"safe-----BEGIN \"}\n\n",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"PRIVATE KEY-----\"}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n"
        );
        let (base_url, server) =
            spawn_server("200 OK", "Content-Type: text/event-stream\r\n", body).await;
        let adapter = provider(&base_url);
        let mut events = adapter.stream(request(), CancellationToken::new());
        assert_eq!(
            events.next().await,
            Some(Ok(ProviderEvent::TextDelta("safe".into())))
        );
        assert!(matches!(
            events.next().await,
            Some(Err(ProviderError::InvalidResponse(_)))
        ));
        assert!(events.next().await.is_none());
        let _ = server.await.unwrap();
    }

    #[test]
    fn text_marker_holdback_handles_each_split_and_benign_utf8() {
        for marker in super::PRIVATE_KEY_MARKERS {
            for split in 1..marker.len() {
                let (safe, held) =
                    super::split_checked_text(String::new(), &marker[..split]).unwrap();
                assert!(safe.is_empty());
                assert!(super::split_checked_text(held, &marker[split..]).is_err());
            }
        }
        let (safe, held) = super::split_checked_text(String::new(), "olá-----BEGIN ").unwrap();
        assert_eq!(safe, "olá");
        let (safe, held) = super::split_checked_text(held, "PUBLIC KEY-----fim").unwrap();
        assert_eq!(format!("{safe}{held}"), "-----BEGIN PUBLIC KEY-----fim");
    }

    #[tokio::test]
    async fn incomplete_marker_is_not_emitted_on_completion_or_before_tool() {
        for body in [
            concat!(
                "data: {\"type\":\"response.output_text.delta\",\"delta\":\"-----BEGIN PRIVATE\"}\n\n",
                "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n"
            ),
            concat!(
                "data: {\"type\":\"response.output_text.delta\",\"delta\":\"-----BEGIN \"}\n\n",
                "data: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"function_call\",\"call_id\":\"id\",\"name\":\"test\",\"arguments\":\"{}\"}}\n\n"
            ),
        ] {
            let (base_url, server) =
                spawn_server("200 OK", "Content-Type: text/event-stream\r\n", body).await;
            let adapter = provider(&base_url);
            let mut events = adapter.stream(request(), CancellationToken::new());
            assert!(matches!(
                events.next().await,
                Some(Err(ProviderError::InvalidResponse(_)))
            ));
            assert!(events.next().await.is_none());
            let _ = server.await.unwrap();
        }
    }

    #[test]
    fn private_key_markers_in_tool_fields_are_rejected() {
        for field in ["call_id", "name", "arguments"] {
            for kind in ["", "ENCRYPTED ", "RSA ", "EC ", "OPENSSH "] {
                let mut payload = serde_json::json!({"item": {
                    "type": "function_call", "call_id": "call", "name": "test", "arguments": "{}"
                }});
                payload["item"][field] = format!("-----BEGIN {kind}PRIVATE KEY-----").into();
                assert!(parse_tool_call(&payload).is_err());
            }
        }
    }

    #[test]
    fn tool_arguments_reject_json_escaped_marker_in_keys_and_values() {
        for arguments in [
            r#"{"nested":[{"value":"-----BEGIN \u0050RIVATE KEY-----"}]}"#,
            r#"{"-----BEGIN \u0052SA PRIVATE KEY-----":"value"}"#,
        ] {
            let payload = serde_json::json!({"item": {
                "type": "function_call", "call_id": "call", "name": "test", "arguments": arguments
            }});
            assert!(parse_tool_call(&payload).is_err());
        }
        let benign = serde_json::json!({"item": {
            "type": "function_call", "call_id": "call", "name": "test", "arguments": r#"{"value":"ordinary"}"#
        }});
        assert!(parse_tool_call(&benign).unwrap().is_some());
    }

    #[test]
    fn tool_arguments_reject_invalid_or_incomplete_json() {
        for arguments in ["not-json", "{\"path\":", "{} trailing", "[1,]"] {
            let payload = serde_json::json!({"item": {
                "type": "function_call", "call_id": "call", "name": "test", "arguments": arguments
            }});
            assert!(parse_tool_call(&payload).is_err());
        }
        for arguments in ["{}", "[]", "null"] {
            let payload = serde_json::json!({"item": {
                "type": "function_call", "call_id": "call", "name": "test", "arguments": arguments
            }});
            assert!(parse_tool_call(&payload).unwrap().is_some());
        }
    }

    #[test]
    fn tool_arguments_reject_duplicate_json_keys_at_any_depth() {
        for arguments in [
            r#"{"key":1,"key":2}"#,
            r#"{"nested":[{"key":1,"\u006bey":2}]}"#,
            r#"{"value":"-----BEGIN \u0050RIVATE KEY-----","value":"ordinary"}"#,
        ] {
            let payload = serde_json::json!({"item": {
                "type": "function_call", "call_id": "call", "name": "test", "arguments": arguments
            }});
            assert!(parse_tool_call(&payload).is_err());
        }
        let distinct = serde_json::json!({"item": {
            "type": "function_call", "call_id": "call", "name": "test",
            "arguments": r#"{"left":{"key":1},"right":{"key":2}}"#
        }});
        assert!(parse_tool_call(&distinct).unwrap().is_some());
    }

    #[tokio::test]
    async fn escaped_marker_in_tool_arguments_is_not_delivered_over_stream() {
        let body = concat!(
            "data: {\"type\":\"response.output_item.done\",\"item\":{",
            "\"type\":\"function_call\",\"call_id\":\"call\",\"name\":\"test\",",
            "\"arguments\":\"{\\\"value\\\":\\\"-----BEGIN \\\\u0050RIVATE KEY-----\\\"}\"}}\n\n"
        );
        let (base_url, server) =
            spawn_server("200 OK", "Content-Type: text/event-stream\r\n", body).await;
        let adapter = provider(&base_url);
        let mut events = adapter.stream(request(), CancellationToken::new());
        assert!(matches!(
            events.next().await,
            Some(Err(ProviderError::InvalidResponse(_)))
        ));
        assert!(events.next().await.is_none());
        let _ = server.await.unwrap();
    }

    #[tokio::test]
    async fn invalid_tool_arguments_are_not_delivered_over_stream() {
        let body = concat!(
            "data: {\"type\":\"response.output_item.done\",\"item\":{",
            "\"type\":\"function_call\",\"call_id\":\"call\",\"name\":\"test\",",
            "\"arguments\":\"{\\\"path\\\":\"}}\n\n"
        );
        let (base_url, server) =
            spawn_server("200 OK", "Content-Type: text/event-stream\r\n", body).await;
        let adapter = provider(&base_url);
        let mut events = adapter.stream(request(), CancellationToken::new());
        assert!(matches!(
            events.next().await,
            Some(Err(ProviderError::InvalidResponse(_)))
        ));
        assert!(events.next().await.is_none());
        let _ = server.await.unwrap();
    }

    #[tokio::test]
    async fn duplicate_event_fields_cannot_hide_failed_status_or_emit_text() {
        for body in [
            "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"failed\",\"status\":\"completed\"}}\n\n",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"first\",\"\\u0064elta\":\"second\"}\n\n",
        ] {
            let (base_url, server) =
                spawn_server("200 OK", "Content-Type: text/event-stream\r\n", body).await;
            let adapter = provider(&base_url);
            let mut events = adapter.stream(request(), CancellationToken::new());
            assert!(matches!(
                events.next().await,
                Some(Err(ProviderError::InvalidResponse(_)))
            ));
            assert!(events.next().await.is_none());
            let _ = server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn conflicting_sse_and_json_event_types_are_rejected() {
        for body in [
            "event: response.failed\ndata: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n",
            "event: response.failed\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"synthetic text\"}\n\n",
        ] {
            let (base_url, server) =
                spawn_server("200 OK", "Content-Type: text/event-stream\r\n", body).await;
            let adapter = provider(&base_url);
            let mut events = adapter.stream(request(), CancellationToken::new());
            assert!(matches!(
                events.next().await,
                Some(Err(ProviderError::InvalidResponse(_)))
            ));
            assert!(events.next().await.is_none());
            let _ = server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn present_non_string_sse_payload_type_is_rejected() {
        for body in [
            "event: response.completed\ndata: {\"type\":null,\"response\":{\"status\":\"completed\"}}\n\n",
            "event: response.output_text.delta\ndata: {\"type\":123,\"delta\":\"synthetic text\"}\n\n",
            "event: response.completed\ndata: {\"type\":[],\"response\":{\"status\":\"completed\"}}\n\n",
        ] {
            let (base_url, server) =
                spawn_server("200 OK", "Content-Type: text/event-stream\r\n", body).await;
            let adapter = provider(&base_url);
            let mut events = adapter.stream(request(), CancellationToken::new());
            assert!(matches!(
                events.next().await,
                Some(Err(ProviderError::InvalidResponse(_)))
            ));
            assert!(events.next().await.is_none());
            let _ = server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn matching_or_generic_sse_event_type_is_accepted() {
        for body in [
            "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n",
            "event: message\ndata: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n",
            "event: response.completed\ndata: {\"response\":{\"status\":\"completed\"}}\n\n",
        ] {
            let (base_url, server) =
                spawn_server("200 OK", "Content-Type: text/event-stream\r\n", body).await;
            let adapter = provider(&base_url);
            let mut events = adapter.stream(request(), CancellationToken::new());
            assert!(events.next().await.is_none());
            let _ = server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn duplicate_tool_argument_keys_are_not_delivered_over_stream() {
        let body = concat!(
            "data: {\"type\":\"response.output_item.done\",\"item\":{",
            "\"type\":\"function_call\",\"call_id\":\"call\",\"name\":\"test\",",
            "\"arguments\":\"{\\\"value\\\":\\\"-----BEGIN \\\\u0050RIVATE KEY-----\\\",",
            "\\\"value\\\":\\\"ordinary\\\"}\"}}\n\n"
        );
        let (base_url, server) =
            spawn_server("200 OK", "Content-Type: text/event-stream\r\n", body).await;
        let adapter = provider(&base_url);
        let mut events = adapter.stream(request(), CancellationToken::new());
        assert!(matches!(
            events.next().await,
            Some(Err(ProviderError::InvalidResponse(_)))
        ));
        assert!(events.next().await.is_none());
        let _ = server.await.unwrap();
    }

    #[test]
    fn untrusted_model_and_error_fields_cannot_inject_terminal_controls() {
        let model_payload = serde_json::json!({
            "models": [{
                "slug": "model-test",
                "display_name": "Model\u{001b}[31m",
                "visibility": "list"
            }]
        });
        let error_payload = serde_json::json!({
            "error": {"code": "invalid_request", "param": "model\u{001b}[31m"}
        });

        assert!(matches!(
            parse_models(model_payload, 200),
            Err(ProviderError::InvalidResponse(_))
        ));
        assert_eq!(
            remote_with_payload(ProviderRemoteError::local(), &error_payload).parameter,
            None
        );
    }

    #[tokio::test]
    async fn real_http_client_streams_text_and_inert_tool_request_with_minimal_payload() {
        let body = concat!(
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"hello\"}\n\n",
            "data: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"function_call\",\"call_id\":\"call-1\",\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\\\"README.md\\\"}\"}}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n"
        );
        let (base_url, server) =
            spawn_server("200 OK", "Content-Type: text/event-stream\r\n", body).await;
        let adapter = provider(&base_url);
        let mut events = adapter.stream(request(), CancellationToken::new());
        let mut observed = Vec::new();
        while let Some(event) = events.next().await {
            observed.push(event.unwrap());
        }
        let wire_request = server.await.unwrap();
        let (headers, request_body) = split_request(&wire_request);
        let json_body: serde_json::Value = serde_json::from_slice(request_body).unwrap();

        assert!(headers.starts_with("POST /v1/responses HTTP/1.1\r\n"));
        assert!(headers.contains("authorization: Bearer synthetic-test-access-token"));
        assert_eq!(json_body["store"], false);
        assert_eq!(json_body["stream"], true);
        assert!(json_body.get("tools").is_none());
        assert_eq!(
            observed,
            vec![
                ProviderEvent::TextDelta("hello".to_owned()),
                ProviderEvent::ToolCallRequested {
                    id: "call-1".to_owned(),
                    name: "read_file".to_owned(),
                    arguments_json: r#"{"path":"README.md"}"#.to_owned(),
                },
            ]
        );
    }

    #[tokio::test]
    async fn model_catalog_uses_authenticated_account_scoped_endpoint() {
        let (base_url, server) = spawn_server(
            "200 OK",
            "Content-Type: application/json\r\n",
            r#"{"models":[{"slug":"model-b","display_name":"Model B","visibility":"list"},{"slug":"hidden","display_name":"Hidden","visibility":"hidden"}]}"#,
        )
        .await;
        let adapter = provider(&base_url);

        let models = adapter
            .available_models(CancellationToken::new())
            .await
            .unwrap();
        let wire_request = server.await.unwrap();
        let (headers, _) = split_request(&wire_request);

        assert!(headers.starts_with("GET /v1/models HTTP/1.1\r\n"));
        assert!(headers.contains("authorization: Bearer synthetic-test-access-token"));
        assert_eq!(
            models,
            vec![ChatGptModel {
                slug: "model-b".to_owned(),
                display_name: "Model B".to_owned(),
            }]
        );
    }

    #[tokio::test]
    async fn model_catalog_rejects_ambiguous_json_fields() {
        for body in [
            r#"{"models":[{"slug":"first","slug":"second","display_name":"Model","visibility":"list"}]}"#,
            r#"{"models":[{"slug":"model","display_name":"Model","visibility":"hidden","\u0076isibility":"list"}]}"#,
            r#"{"models":[],"models":[{"slug":"model","display_name":"Model","visibility":"list"}]}"#,
        ] {
            let (base_url, server) =
                spawn_server("200 OK", "Content-Type: application/json\r\n", body).await;
            let adapter = provider(&base_url);
            assert!(matches!(
                adapter.available_models(CancellationToken::new()).await,
                Err(ProviderError::InvalidResponse(_))
            ));
            let _ = server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn model_catalog_rejects_return_of_its_access_token() {
        for (status, headers, body) in [
            (
                "200 OK",
                "Content-Type: application/json\r\n",
                r#"{"models":[{"slug":"prefix-synthetic-test-access-token-suffix","display_name":"Model","visibility":"list"}]}"#,
            ),
            (
                "200 OK",
                "Content-Type: application/json\r\n",
                r#"{"models":[{"slug":"safe","display_name":"synthetic-test-access-\u0074oken","visibility":"list"}]}"#,
            ),
            (
                "401 Unauthorized",
                "Content-Type: application/json\r\nX-Request-Id: synthetic-test-access-token\r\n",
                r#"{"error":{"code":"invalid_token"}}"#,
            ),
            (
                "401 Unauthorized",
                "Content-Type: application/json\r\n",
                r#"{"error":{"code":"synthetic-test-access-token"}}"#,
            ),
            (
                "401 Unauthorized",
                "Content-Type: application/json\r\n",
                r#"{"error":{"param":"synthetic-test-access-token"}}"#,
            ),
        ] {
            let (base_url, server) = spawn_server(status, headers, body).await;
            let adapter = provider(&base_url);
            match adapter.available_models(CancellationToken::new()).await {
                Err(ProviderError::InvalidResponse(remote)) => {
                    assert!(remote.code.is_none());
                    assert!(remote.parameter.is_none());
                    assert!(remote.request_id.is_none());
                }
                _ => panic!("catalog must reject an echoed access token"),
            }
            let _ = server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn model_catalog_rejects_private_key_markers_in_display_names() {
        for body in [
            r#"{"models":[{"slug":"safe","display_name":"Safe","visibility":"list"},{"slug":"other","display_name":"-----BEGIN PRIVATE KEY-----","visibility":"list"}]}"#,
            r#"{"models":[{"slug":"other","display_name":"-----BEGIN \u0052SA PRIVATE KEY-----","visibility":"list"}]}"#,
        ] {
            let (base_url, server) =
                spawn_server("200 OK", "Content-Type: application/json\r\n", body).await;
            let adapter = provider(&base_url);
            assert!(matches!(
                adapter.available_models(CancellationToken::new()).await,
                Err(ProviderError::InvalidResponse(_))
            ));
            let _ = server.await.unwrap();
        }
        for marker in super::PRIVATE_KEY_MARKERS {
            let payload = serde_json::json!({"models":[{"slug":"model","display_name":marker,"visibility":"list"}]});
            assert!(matches!(
                parse_models(payload, 200),
                Err(ProviderError::InvalidResponse(_))
            ));
        }
    }

    #[tokio::test]
    async fn streaming_errors_do_not_return_the_access_token_in_metadata() {
        for (status, headers, body) in [
            (
                "401 Unauthorized",
                "Content-Type: application/json\r\nX-Request-Id: synthetic-test-access-token\r\n",
                r#"{"error":{"code":"invalid_token"}}"#,
            ),
            (
                "401 Unauthorized",
                "Content-Type: application/json\r\n",
                r#"{"error":{"code":"synthetic-test-access-token"}}"#,
            ),
            (
                "401 Unauthorized",
                "Content-Type: application/json\r\n",
                r#"{"error":{"param":"synthetic-test-access-\u0074oken"}}"#,
            ),
            (
                "200 OK",
                "Content-Type: text/event-stream\r\nX-Request-Id: synthetic-test-access-token\r\n",
                "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n",
            ),
            (
                "200 OK",
                "Content-Type: text/event-stream\r\n",
                "data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"code\":\"synthetic-test-access-token\"}}}\n\n",
            ),
            (
                "200 OK",
                "Content-Type: text/event-stream\r\n",
                "data: {\"type\":\"error\",\"error\":{\"param\":\"synthetic-test-access-\\u0074oken\"}}\n\n",
            ),
        ] {
            let (base_url, server) = spawn_server(status, headers, body).await;
            let adapter = provider(&base_url);
            let mut events = adapter.stream(request(), CancellationToken::new());
            match events.next().await {
                Some(Err(ProviderError::InvalidResponse(remote))) => {
                    assert!(remote.code.is_none());
                    assert!(remote.parameter.is_none());
                    assert!(remote.request_id.is_none());
                }
                _ => panic!("stream must reject echoed access token metadata"),
            }
            assert!(events.next().await.is_none());
            let _ = server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn usage_limit_preserves_status_code_parameter_request_id_and_retry_after() {
        let (base_url, server) = spawn_server(
            "429 Too Many Requests",
            "Content-Type: application/json\r\nRetry-After: 7\r\nX-Request-Id: req-synthetic\r\n",
            r#"{"error":{"code":"subscription_sharing_usage_limit_exceeded","param":"model"}}"#,
        )
        .await;
        let adapter = provider(&base_url);
        let mut events = adapter.stream(request(), CancellationToken::new());
        let error = events.next().await.unwrap().unwrap_err();
        let _ = server.await.unwrap();

        assert_eq!(
            error,
            ProviderError::RateLimited {
                retry_after: Some(Duration::from_secs(7)),
                remote: ProviderRemoteError {
                    status: Some(429),
                    code: Some("subscription_sharing_usage_limit_exceeded".to_owned()),
                    parameter: Some("model".to_owned()),
                    request_id: Some("req-synthetic".to_owned()),
                    response_shape: Some(ProviderResponseShape::ErrorObject),
                },
            }
        );
    }

    #[tokio::test]
    async fn stream_requires_event_stream_content_type() {
        let (base_url, server) = spawn_server(
            "200 OK",
            "Content-Type: application/json\r\n",
            r#"{"type":"response.completed"}"#,
        )
        .await;
        let adapter = provider(&base_url);
        let mut events = adapter.stream(request(), CancellationToken::new());

        assert_eq!(
            events.next().await,
            Some(Err(ProviderError::InvalidResponse(ProviderRemoteError {
                status: Some(200),
                code: Some("client_unexpected_content_type".to_owned()),
                ..ProviderRemoteError::local()
            })))
        );
        let _ = server.await.unwrap();
    }

    #[tokio::test]
    async fn malformed_successful_event_reports_a_safe_local_diagnostic_code() {
        let (base_url, server) = spawn_server(
            "200 OK",
            "Content-Type: text/event-stream\r\n",
            "data: not-json\n\n",
        )
        .await;
        let adapter = provider(&base_url);
        let mut events = adapter.stream(request(), CancellationToken::new());

        assert_eq!(
            events.next().await,
            Some(Err(ProviderError::InvalidResponse(ProviderRemoteError {
                status: Some(200),
                code: Some("client_invalid_event_json".to_owned()),
                ..ProviderRemoteError::local()
            })))
        );
        let _ = server.await.unwrap();
    }

    #[tokio::test]
    async fn unexpected_media_type_does_not_reflect_untrusted_header() {
        let (base_url, server) = spawn_server(
            "200 OK",
            "Content-Type: application/synthetic-private-value\r\n",
            "{}",
        )
        .await;
        let adapter = provider(&base_url);
        let mut events = adapter.stream(request(), CancellationToken::new());

        assert_eq!(
            events.next().await,
            Some(Err(ProviderError::InvalidResponse(ProviderRemoteError {
                status: Some(200),
                code: Some("client_unexpected_content_type".to_owned()),
                ..ProviderRemoteError::local()
            })))
        );
        let _ = server.await.unwrap();
    }

    #[tokio::test]
    async fn missing_content_type_accepts_only_a_complete_valid_event_stream() {
        let body = concat!(
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"hello\"}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n"
        );
        let (base_url, server) = spawn_server("200 OK", "", body).await;
        let adapter = provider(&base_url);
        let mut events = adapter.stream(request(), CancellationToken::new());

        assert_eq!(
            events.next().await.unwrap().unwrap(),
            ProviderEvent::TextDelta("hello".to_owned())
        );
        assert!(events.next().await.is_none());
        let _ = server.await.unwrap();
    }

    #[tokio::test]
    async fn completion_event_requires_an_explicit_completed_response_status() {
        for body in [
            "data: {\"type\":\"response.completed\"}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"failed\"}}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"incomplete\"}}\n\n",
            "event: response.completed\ndata: {}\n\n",
        ] {
            let (base_url, server) =
                spawn_server("200 OK", "Content-Type: text/event-stream\r\n", body).await;
            let adapter = provider(&base_url);
            let mut events = adapter.stream(request(), CancellationToken::new());
            assert!(matches!(
                events.next().await,
                Some(Err(ProviderError::InvalidResponse(_)))
            ));
            assert!(events.next().await.is_none());
            let _ = server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn stream_eof_before_response_completed_is_not_reported_as_success() {
        let (base_url, server) = spawn_server(
            "200 OK",
            "",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\n\n",
        )
        .await;
        let adapter = provider(&base_url);
        let mut events = adapter.stream(request(), CancellationToken::new());

        assert_eq!(
            events.next().await.unwrap().unwrap(),
            ProviderEvent::TextDelta("partial".to_owned())
        );
        assert!(matches!(
            events.next().await,
            Some(Err(ProviderError::TemporarilyUnavailable(_)))
        ));
        let _ = server.await.unwrap();
    }

    #[tokio::test]
    async fn cancellation_interrupts_an_open_remote_stream() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _request = read_http_request(&mut stream).await;
            let body = "data: {\"type\":\"response.output_text.delta\",\"delta\":\"ready\"}\n\n";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                body.len() + 1024
            );
            stream.write_all(response.as_bytes()).await.unwrap();
            stream.flush().await.unwrap();
            let mut byte = [0_u8; 1];
            let _ = stream.read(&mut byte).await;
        });
        let adapter = provider(&format!("http://{address}/v1/"));
        let cancellation = CancellationToken::new();
        let mut events = adapter.stream(request(), cancellation.clone());

        assert_eq!(
            events.next().await.unwrap().unwrap(),
            ProviderEvent::TextDelta("ready".to_owned())
        );
        cancellation.cancel();
        assert_eq!(events.next().await.unwrap(), Err(ProviderError::Cancelled));
        server.abort();
    }

    #[test]
    fn oversized_tool_request_is_rejected_as_data_without_execution() {
        let payload = serde_json::json!({
            "item": {
                "type": "function_call",
                "call_id": "call-1",
                "name": "read_file",
                "arguments": "x".repeat(64 * 1024 + 1),
            }
        });

        assert_eq!(parse_tool_call(&payload), Err(()));
    }

    #[tokio::test]
    async fn cancellation_before_polling_never_sends_a_request() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let accept = tokio::spawn(async move { listener.accept().await });
        let adapter = provider(&format!("http://{address}/v1/"));
        let cancellation = CancellationToken::new();
        let mut events = adapter.stream(request(), cancellation.clone());
        cancellation.cancel();

        assert_eq!(events.next().await.unwrap(), Err(ProviderError::Cancelled));
        assert!(
            tokio::time::timeout(Duration::from_millis(50), accept)
                .await
                .is_err()
        );
    }

    async fn spawn_server(
        status: &'static str,
        headers: &'static str,
        body: &'static str,
    ) -> (String, JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let request = read_http_request(&mut stream).await;
            let response = format!(
                "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
            request
        });
        (format!("http://{address}/v1/"), task)
    }

    async fn read_http_request(stream: &mut TcpStream) -> String {
        let mut request = Vec::new();
        let mut chunk = [0_u8; 1024];
        loop {
            let read = stream.read(&mut chunk).await.unwrap();
            assert_ne!(read, 0, "client closed before sending request");
            request.extend_from_slice(&chunk[..read]);
            if let Some((header_end, content_length)) = request_content_length(&request)
                && request.len() >= header_end + content_length
            {
                break;
            }
        }
        String::from_utf8(request).unwrap()
    }

    fn request_content_length(request: &[u8]) -> Option<(usize, usize)> {
        let header_end = request
            .windows(4)
            .position(|window| window == b"\r\n\r\n")?
            + 4;
        let headers = std::str::from_utf8(&request[..header_end]).ok()?;
        let content_length = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        Some((header_end, content_length))
    }

    fn split_request(request: &str) -> (&str, &[u8]) {
        let header_end = request.find("\r\n\r\n").unwrap() + 4;
        (&request[..header_end], &request.as_bytes()[header_end..])
    }
}
