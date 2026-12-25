//! What lets the models answer: API keys, and the person's sign-in to ChatGPT.

use crate::brains::Kind;
use crate::{StartOptions, chatgpt_account, env_file, key_store};
use anyhow::Context;
use osd_engine::chatgpt::Account;
use osd_engine::local::Access;
use osd_engine::provider::Provider;
use osd_engine::realtime::ApiKey;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, PoisonError};

/// The ways to what the models need.
#[derive(Debug)]
pub struct Accounts {
    chatgpt: Account,
    /// The `.env` file of the repository the app was started from.
    env_file: Option<PathBuf>,
    /// The keychain item the person named for the key.
    keychain_service: Option<String>,
    keychain_account: Option<String>,
    /// Whose key is in it: that of the model the app was started with.
    keychain_provider: Provider,
    /// The keys found so far. The keychain can ask the person each time one is read.
    keys: Mutex<Vec<(Provider, ApiKey)>>,
}

impl Accounts {
    /// The ways that `options` and the app's own files lead to.
    pub fn new(options: &StartOptions, env_file: Option<&Path>) -> Self {
        Self {
            chatgpt: chatgpt_account::load(),
            env_file: env_file.map(Path::to_owned),
            keychain_service: options.keychain_service.clone(),
            keychain_account: options.keychain_account.clone(),
            keychain_provider: options.kind().key_provider().unwrap_or(Provider::Anthropic),
            keys: Mutex::default(),
        }
    }

    /// The person's sign-in to ChatGPT.
    pub fn chatgpt(&self) -> &Account {
        &self.chatgpt
    }

    /// The API key for `provider`.
    ///
    /// # Errors
    /// Returns an error that says how to give one when there is none.
    pub fn key(&self, provider: Provider) -> anyhow::Result<ApiKey> {
        let mut keys = self.keys.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, key)) = keys.iter().find(|(known, _)| *known == provider) {
            return Ok(key.clone());
        }
        let key = self.find_key(provider)?;
        keys.push((provider, key.clone()));
        Ok(key)
    }

    /// Has `key` be the one for `provider` until the app ends.
    pub fn use_key(&self, provider: Provider, key: ApiKey) {
        let mut keys = self.keys.lock().unwrap_or_else(PoisonError::into_inner);
        keys.retain(|(known, _)| *known != provider);
        keys.push((provider, key));
    }

    /// What lets `model` answer, which is not a realtime one.
    ///
    /// # Errors
    /// Returns an error that says what to do when it is missing.
    pub fn access(&self, model: &str) -> anyhow::Result<Access> {
        match Kind::of(model) {
            Kind::Claude => Ok(Access::AnthropicKey(self.key(Provider::Anthropic)?)),
            Kind::OpenAi => Ok(Access::OpenAiKey(self.key(Provider::OpenAi)?)),
            Kind::ChatGpt | Kind::Realtime => {
                anyhow::ensure!(
                    self.chatgpt.is_signed_in(),
                    "{model} answers as a part of a ChatGPT plan: run `openskydrive sign-in`, or open the OpenSkyDrive app to sign in"
                );
                Ok(Access::ChatGptPlan(self.chatgpt.clone()))
            }
        }
    }

    /// Reads the API key for `provider`. The environment comes first, then the `.env` file of the
    /// repository the app was started from. Unless a keychain item is named, the key pasted into
    /// the app comes next, so that a key entered in setup is the one used. Last is the keychain
    /// item, read through the system's own `security` tool, which the keychain already trusts to
    /// read an item made on the command line. When an item is named, the app's own key is never
    /// used in its place: a mistyped name must not start a session on another key.
    fn find_key(&self, provider: Provider) -> anyhow::Result<ApiKey> {
        let variable = provider.key_variable();
        let in_env_file = || {
            let text = std::fs::read_to_string(self.env_file.as_deref()?).ok()?;
            env_file::value(&text, variable)
        };
        let is_key = |key: &String| !key.trim().is_empty();
        if let Some(key) = std::env::var(variable).ok().filter(is_key).or_else(in_env_file) {
            return Ok(ApiKey::new(&key));
        }
        let named = self.named_item(provider);
        if named.is_none()
            && let Some(key) = key_store::load(provider)
        {
            return Ok(ApiKey::new(&key));
        }
        let (service, account) = named.unwrap_or_default();
        let service = service.unwrap_or(match provider {
            Provider::Anthropic => "openskydrive.anthropic",
            Provider::OpenAi => "openskydrive.openai",
        });
        let account = account.unwrap_or("default");
        let output = Command::new("/usr/bin/security")
            .args(["find-generic-password", "-s", service, "-a", account, "-w"])
            .output()
            .context("could not run /usr/bin/security")?;
        let key = ApiKey::new(&String::from_utf8_lossy(&output.stdout));
        if !output.status.success() || key.is_empty() {
            anyhow::bail!(
                "no {} API key: write {variable}=... into the .env file of the project, open the OpenSkyDrive app to set one up, or store one in the keychain under service `{service}`, account `{account}`",
                provider.name()
            );
        }
        Ok(key)
    }

    /// The service and the account of the keychain item the person named for `provider`'s key.
    /// The one for another company's key is not read, which would send that key to `provider`.
    fn named_item(&self, provider: Provider) -> Option<(Option<&str>, Option<&str>)> {
        let item = (self.keychain_service.as_deref(), self.keychain_account.as_deref());
        (provider == self.keychain_provider && item != (None, None)).then_some(item)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Accounts with an API key of each company, and with a ChatGPT plan that has `models` when there
    /// are any.
    pub(crate) fn accounts(models: &[(&str, &str)]) -> Accounts {
        let listed: Vec<_> =
            models.iter().map(|(slug, name)| serde_json::json!({ "slug": slug, "name": name })).collect();
        let signed_in = serde_json::json!({
            "registration": {
                "client_id": "oaiapp_test",
                "person": { "subject": "someone", "email": "me@example.org" },
            },
            "tokens": { "access": "access", "refresh": "refresh", "expires_at": u32::MAX },
            "models": listed,
        });
        let kept = (!models.is_empty()).then(|| signed_in.to_string());
        Accounts {
            chatgpt: Account::new(kept.as_deref(), |_| Ok(())),
            env_file: None,
            keychain_service: None,
            keychain_account: None,
            keychain_provider: Provider::Anthropic,
            keys: Mutex::new(vec![
                (Provider::Anthropic, ApiKey::new("sk-ant-test")),
                (Provider::OpenAi, ApiKey::new("sk-test")),
            ]),
        }
    }

    #[test]
    fn each_model_is_let_in_by_what_it_needs() {
        let signed_out = accounts(&[]);
        assert!(matches!(signed_out.access("claude-haiku-5-5"), Ok(Access::AnthropicKey(_))));
        assert!(matches!(signed_out.access("openai/gpt-6-luna"), Ok(Access::OpenAiKey(_))));
        let refusal = signed_out.access("gpt-6-luna").expect_err("nobody is signed in").to_string();
        assert!(refusal.contains("openskydrive sign-in"), "{refusal}");
        let signed_in = accounts(&[("gpt-6-luna", "GPT-6 Luna")]);
        assert!(matches!(signed_in.access("gpt-6-luna"), Ok(Access::ChatGptPlan(_))));
    }

    #[test]
    fn a_keychain_item_named_for_one_company_is_not_read_for_the_other() {
        let accounts = Accounts { keychain_service: Some("mine".to_owned()), ..accounts(&[]) };
        assert_eq!(accounts.named_item(Provider::Anthropic), Some((Some("mine"), None)));
        assert_eq!(accounts.named_item(Provider::OpenAi), None);
    }

    #[test]
    fn a_key_the_person_gave_replaces_the_one_before() {
        // Whether it is empty is all that can be seen of a key.
        let accounts = accounts(&[]);
        assert!(!accounts.key(Provider::Anthropic).expect("a key").is_empty());
        accounts.use_key(Provider::Anthropic, ApiKey::new(""));
        assert!(accounts.key(Provider::Anthropic).expect("a key").is_empty());
    }
}
