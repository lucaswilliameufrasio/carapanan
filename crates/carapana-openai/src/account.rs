use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};

const PLAN_USAGE_SCOPE: &str = "chatgpt.tokens.use.direct";

/// Account information for explicit display; identifiers may be personal data.
#[derive(Clone, PartialEq, Eq)]
pub struct AccountSummary {
    pub client_id: String,
    pub subject: String,
    pub email: Option<String>,
    pub plan_usage_enabled: bool,
    pub has_refresh_token: bool,
    pub expires_at_unix_seconds: u64,
}

impl std::fmt::Debug for AccountSummary {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AccountSummary")
            .field("identifiers", &"[redacted]")
            .field("plan_usage_enabled", &self.plan_usage_enabled)
            .field("has_refresh_token", &self.has_refresh_token)
            .field("expires_at_unix_seconds", &self.expires_at_unix_seconds)
            .finish()
    }
}

/// Validated SIWC account credentials. Secret values intentionally have no `Debug` or
/// `Display` implementation and are only exposed inside this integration crate.
pub struct ChatGptAccount {
    client_id: String,
    subject: String,
    email: Option<String>,
    scopes: Vec<String>,
    access_token: SecretString,
    refresh_token: Option<SecretString>,
    id_token: SecretString,
    expires_at_unix_seconds: u64,
}

pub(crate) struct ChatGptAccountData {
    pub(crate) client_id: String,
    pub(crate) subject: String,
    pub(crate) email: Option<String>,
    pub(crate) scopes: Vec<String>,
    pub(crate) access_token: String,
    pub(crate) refresh_token: Option<String>,
    pub(crate) id_token: String,
    pub(crate) expires_at_unix_seconds: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StoredAccount {
    pub(crate) version: u8,
    pub(crate) client_id: String,
    pub(crate) subject: String,
    pub(crate) email: Option<String>,
    pub(crate) scopes: Vec<String>,
    pub(crate) access_token: String,
    pub(crate) refresh_token: Option<String>,
    pub(crate) id_token: String,
    pub(crate) expires_at_unix_seconds: u64,
}

impl ChatGptAccount {
    pub(crate) fn new(data: ChatGptAccountData) -> Self {
        Self {
            client_id: data.client_id,
            subject: data.subject,
            email: data.email,
            scopes: data.scopes,
            access_token: SecretString::from(data.access_token),
            refresh_token: data.refresh_token.map(SecretString::from),
            id_token: SecretString::from(data.id_token),
            expires_at_unix_seconds: data.expires_at_unix_seconds,
        }
    }

    pub fn summary(&self) -> AccountSummary {
        self.summary_against(std::slice::from_ref(self))
    }

    /// Summaries for a single listing, checked against credentials of every listed account.
    /// This does not classify other secrets or transformed/fragmented token values.
    pub fn summaries(accounts: &[Self]) -> Vec<AccountSummary> {
        accounts
            .iter()
            .map(|account| account.summary_against(accounts))
            .collect()
    }

    fn summary_against(&self, accounts: &[Self]) -> AccountSummary {
        let contains_secret = |value: &str| {
            accounts
                .iter()
                .flat_map(|account| {
                    [
                        Some(account.access_token.expose_secret()),
                        account
                            .refresh_token
                            .as_ref()
                            .map(|token| token.expose_secret()),
                        Some(account.id_token.expose_secret()),
                    ]
                })
                .flatten()
                .any(|secret| !secret.is_empty() && value.contains(secret))
        };
        AccountSummary {
            client_id: if contains_secret(&self.client_id) {
                String::new()
            } else {
                self.client_id.clone()
            },
            subject: if contains_secret(&self.subject) {
                String::new()
            } else {
                self.subject.clone()
            },
            email: self
                .email
                .as_ref()
                .filter(|email| !contains_secret(email))
                .cloned(),
            plan_usage_enabled: self.plan_usage_enabled(),
            has_refresh_token: self.refresh_token.is_some(),
            expires_at_unix_seconds: self.expires_at_unix_seconds,
        }
    }

    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    pub fn subject(&self) -> &str {
        &self.subject
    }

    pub fn email(&self) -> Option<&str> {
        self.email.as_deref()
    }

    pub fn scopes(&self) -> &[String] {
        &self.scopes
    }

    pub fn plan_usage_enabled(&self) -> bool {
        self.scopes.iter().any(|scope| scope == PLAN_USAGE_SCOPE)
    }

    pub fn expires_at_unix_seconds(&self) -> u64 {
        self.expires_at_unix_seconds
    }

    pub(crate) fn access_token(&self) -> &str {
        self.access_token.expose_secret()
    }

    pub(crate) fn refresh_token(&self) -> Option<&str> {
        self.refresh_token.as_ref().map(ExposeSecret::expose_secret)
    }

    pub(crate) fn id_token(&self) -> &str {
        self.id_token.expose_secret()
    }

    pub(crate) fn without_refresh_token(&self) -> Self {
        Self::new(ChatGptAccountData {
            client_id: self.client_id.clone(),
            subject: self.subject.clone(),
            email: self.email.clone(),
            scopes: self.scopes.clone(),
            access_token: self.access_token.expose_secret().to_owned(),
            refresh_token: None,
            id_token: self.id_token.expose_secret().to_owned(),
            expires_at_unix_seconds: self.expires_at_unix_seconds,
        })
    }

    pub(crate) fn to_stored(&self) -> StoredAccount {
        StoredAccount {
            version: 1,
            client_id: self.client_id.clone(),
            subject: self.subject.clone(),
            email: self.email.clone(),
            scopes: self.scopes.clone(),
            access_token: self.access_token.expose_secret().to_owned(),
            refresh_token: self
                .refresh_token
                .as_ref()
                .map(|token| token.expose_secret().to_owned()),
            id_token: self.id_token.expose_secret().to_owned(),
            expires_at_unix_seconds: self.expires_at_unix_seconds,
        }
    }

    pub(crate) fn from_stored(record: StoredAccount) -> Option<Self> {
        if record.version != 1
            || !valid_client_id(&record.client_id)
            || record.subject.is_empty()
            || record.subject.len() > 4096
            || record
                .email
                .as_ref()
                .is_some_and(|email| email.len() > 4096)
            || record.scopes.len() > 100
            || record
                .scopes
                .iter()
                .any(|scope| scope.is_empty() || scope.len() > 256)
            || record.access_token.is_empty()
            || record.access_token.len() > 16_384
            || record
                .refresh_token
                .as_ref()
                .is_some_and(|token| token.is_empty() || token.len() > 16_384)
            || record.id_token.is_empty()
            || record.id_token.len() > 32_768
            || record.expires_at_unix_seconds == 0
        {
            return None;
        }

        Some(Self::new(ChatGptAccountData {
            client_id: record.client_id,
            subject: record.subject,
            email: record.email,
            scopes: record.scopes,
            access_token: record.access_token,
            refresh_token: record.refresh_token,
            id_token: record.id_token,
            expires_at_unix_seconds: record.expires_at_unix_seconds,
        }))
    }
}

fn valid_client_id(client_id: &str) -> bool {
    !client_id.is_empty()
        && client_id.len() <= 200
        && client_id != "dynamic_agent_client"
        && client_id.bytes().all(|byte| byte.is_ascii_graphic())
}

#[cfg(test)]
mod privacy_tests {
    use super::{AccountSummary, ChatGptAccount, ChatGptAccountData};

    #[test]
    fn account_summary_never_exposes_known_tokens_in_identifiers() {
        for token_field in 0..3 {
            let token = "synthetic-secret-token";
            let account = ChatGptAccount::new(ChatGptAccountData {
                client_id: format!("client-{token}"),
                subject: format!("subject-{token}"),
                email: Some(format!("{token}@example.invalid")),
                scopes: vec![],
                access_token: if token_field == 0 {
                    token
                } else {
                    "access-other"
                }
                .into(),
                refresh_token: Some(
                    if token_field == 1 {
                        token
                    } else {
                        "refresh-other"
                    }
                    .into(),
                ),
                id_token: if token_field == 2 { token } else { "id-other" }.into(),
                expires_at_unix_seconds: 123,
            });
            let summary = account.summary();
            assert!(!summary.client_id.contains(token));
            assert!(!summary.subject.contains(token));
            assert!(!summary.email.as_deref().unwrap_or("").contains(token));
            assert!(account.client_id().contains(token));
            assert!(account.subject().contains(token));
        }
    }

    #[test]
    fn short_token_cannot_leak_through_a_redaction_placeholder() {
        let account = ChatGptAccount::new(ChatGptAccountData {
            client_id: "client".into(),
            subject: "subject".into(),
            email: Some("email@example.invalid".into()),
            scopes: vec![],
            access_token: "e".into(),
            refresh_token: None,
            id_token: "unrelated".into(),
            expires_at_unix_seconds: 123,
        });
        let summary = account.summary();
        assert!(!summary.client_id.contains('e'));
        assert!(!summary.subject.contains('e'));
        assert!(summary.email.is_none());
    }

    #[test]
    fn multi_account_summaries_hide_other_accounts_tokens() {
        for kind in 0..3 {
            let marker = "synthetic-cross-account-secret";
            let first = ChatGptAccount::new(ChatGptAccountData {
                client_id: "ordinary-client".into(),
                subject: "ordinary-subject".into(),
                email: Some("ordinary@example.invalid".into()),
                scopes: vec![],
                access_token: if kind == 0 { marker } else { "first-access" }.into(),
                refresh_token: Some(if kind == 1 { marker } else { "first-refresh" }.into()),
                id_token: if kind == 2 { marker } else { "first-id" }.into(),
                expires_at_unix_seconds: 123,
            });
            let second = ChatGptAccount::new(ChatGptAccountData {
                client_id: format!("client-{marker}"),
                subject: format!("subject-{marker}"),
                email: Some(format!("{marker}@example.invalid")),
                scopes: vec![],
                access_token: "second-access".into(),
                refresh_token: None,
                id_token: "second-id".into(),
                expires_at_unix_seconds: 123,
            });
            let accounts = [first, second];
            let summaries = ChatGptAccount::summaries(&accounts);
            assert_eq!(summaries[0].client_id, "ordinary-client");
            assert_eq!(summaries[1].client_id, "");
            assert_eq!(summaries[1].subject, "");
            assert!(summaries[1].email.is_none());
            assert!(accounts[1].client_id().contains(marker));
        }
    }

    #[test]
    fn account_summary_debug_hides_identifiers_but_retains_state() {
        let summary = AccountSummary {
            client_id: "synthetic-client-id".into(),
            subject: "synthetic-subject".into(),
            email: Some("synthetic-email@example.invalid".into()),
            plan_usage_enabled: true,
            has_refresh_token: false,
            expires_at_unix_seconds: 123,
        };
        let debug = format!("{summary:?}");
        assert!(!debug.contains("synthetic-client-id"));
        assert!(!debug.contains("synthetic-subject"));
        assert!(!debug.contains("synthetic-email"));
        assert!(debug.contains("plan_usage_enabled: true"));
        assert_eq!(
            summary.email.as_deref(),
            Some("synthetic-email@example.invalid")
        );
    }
}
