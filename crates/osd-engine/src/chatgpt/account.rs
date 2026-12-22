//! The person's sign-in to ChatGPT: what is kept of it between launches, and the tokens that let
//! requests in.

use super::identity::Person;
use super::site::{Site, SiteError};
use crate::realtime::ApiKey;
use aws_lc_rs::error::Unspecified;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

/// A token with less time left than this, in seconds, is replaced, so that none runs out on the
/// way.
const TO_SPARE: u64 = 5 * 60;
/// What the service says of a refresh token that will never work again.
const SPENT: [&str; 6] = [
    "invalid_grant",
    "invalid_refresh_token",
    "token_expired",
    "refresh_token_expired",
    "refresh_token_invalidated",
    "refresh_token_reused",
];
/// What the tokens are for.
pub(super) const RESOURCE: &str = "https://api.openai.com/v1";

/// Why there is no token.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AccountError {
    /// Nobody is signed in, or the sign-in was ended at the service.
    #[error("OpenSkyDrive is not signed in to ChatGPT")]
    SignedOut,
    /// There was no answer. It may work later.
    #[error("ChatGPT cannot be reached: {0}")]
    Unreachable(String),
    /// The service said no.
    #[error("ChatGPT refused: {0}")]
    Refused(String),
}

impl From<SiteError> for AccountError {
    fn from(error: SiteError) -> Self {
        match error {
            SiteError::Unreachable(reason) => Self::Unreachable(reason),
            SiteError::Refused { status, code } if code.is_empty() => Self::Refused(status.to_string()),
            SiteError::Refused { code, .. } => Self::Refused(code),
        }
    }
}

/// A model the person's plan has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanModel {
    /// What it is asked by, such as `gpt-6.1-terra`.
    pub slug: String,
    /// What the person knows it by.
    pub name: String,
}

/// What lets requests in.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Tokens {
    access: String,
    /// Gets the next two. It works once.
    refresh: String,
    /// When the first one runs out, in seconds since 1970.
    expires_at: u64,
}

impl Tokens {
    /// The tokens in an answer of the service, when they are all there.
    pub fn read(answer: &Value) -> Option<Self> {
        let text = |name: &str| answer[name].as_str().filter(|text| !text.is_empty()).map(str::to_owned);
        Some(Self {
            access: text("access_token")?,
            refresh: text("refresh_token")?,
            expires_at: now() + answer["expires_in"].as_u64()?,
        })
    }
}

/// What the service knows this app by.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Registration {
    /// The name it gave the app.
    pub client_id: String,
    /// Who signed in with it. `None` until they allowed the use of their plan.
    pub person: Option<Person>,
}

/// All that is kept.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Kept {
    /// Tells this Mac from the person's other ones.
    host_id: Option<String>,
    registration: Option<Registration>,
    tokens: Option<Tokens>,
    #[serde(default)]
    models: Vec<PlanModel>,
}

type Save = Box<dyn Fn(&str) -> std::io::Result<()> + Send + Sync>;

/// The way to the person's ChatGPT plan. Copies are of the same sign-in.
#[derive(Clone)]
pub struct Account(Arc<Desk>);

struct Desk {
    site: Site,
    kept: Mutex<Kept>,
    save: Save,
    /// Held while the tokens are renewed, which takes a request.
    renewal: Mutex<()>,
}

impl std::fmt::Debug for Account {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Account").field("is_signed_in", &self.is_signed_in()).finish_non_exhaustive()
    }
}

impl Account {
    /// The sign-in in `kept`, the text that was handed to `save` last. That text is a secret.
    pub fn new(
        kept: Option<&str>,
        save: impl Fn(&str) -> std::io::Result<()> + Send + Sync + 'static,
    ) -> Self {
        Self::at(Site::default(), kept, save)
    }

    pub(super) fn at(
        site: Site,
        kept: Option<&str>,
        save: impl Fn(&str) -> std::io::Result<()> + Send + Sync + 'static,
    ) -> Self {
        let kept = kept.map(serde_json::from_str).transpose().unwrap_or_else(|_| {
            tracing::warn!("the sign-in to ChatGPT that was kept cannot be read");
            None
        });
        Self(Arc::new(Desk {
            site,
            kept: Mutex::new(kept.unwrap_or_default()),
            save: Box::new(save),
            renewal: Mutex::new(()),
        }))
    }

    /// True while requests can be let in, as far as this Mac knows.
    pub fn is_signed_in(&self) -> bool {
        self.kept().tokens.is_some()
    }

    /// The address of the account that signed in.
    pub fn email(&self) -> Option<String> {
        let kept = self.kept();
        kept.tokens.as_ref()?;
        kept.registration.as_ref()?.person.as_ref()?.email.clone()
    }

    /// The models the plan had when that was last asked, in the service's order.
    pub fn models(&self) -> Vec<PlanModel> {
        self.kept().models.clone()
    }

    /// Asks which models the plan has. Blocks until there is an answer.
    ///
    /// # Errors
    /// Returns an error when there is none.
    pub fn refresh_models(&self) -> Result<(), AccountError> {
        let token = self.access_token()?;
        let answer = self.site().get(&format!("{}/models", self.site().api), Some(&token))?;
        let listed = answer["models"].as_array().into_iter().flatten();
        let models: Vec<_> = listed
            .filter(|model| model["visibility"] == "list")
            .filter_map(|model| {
                let text = |name: &str| model[name].as_str().map(str::to_owned);
                Some(PlanModel { slug: text("slug")?, name: text("display_name")? })
            })
            .collect();
        if !models.is_empty() && models != self.models() {
            self.change(|kept| kept.models = models);
        }
        Ok(())
    }

    /// A token that lets requests in. When the last one is about to run out it is replaced
    /// first, which blocks until the service answers.
    ///
    /// # Errors
    /// Returns an error when nobody is signed in or the service does not give one.
    pub fn access_token(&self) -> Result<ApiKey, AccountError> {
        if let Some(token) = self.token_lasting(TO_SPARE)? {
            return Ok(token);
        }
        let _renewal = lock(&self.0.renewal);
        // Somebody else may have replaced it in the meantime.
        if let Some(token) = self.token_lasting(TO_SPARE)? {
            return Ok(token);
        }
        match self.renew() {
            Err(AccountError::Unreachable(reason)) => {
                self.token_lasting(0)?.ok_or(AccountError::Unreachable(reason))
            }
            renewed => renewed,
        }
    }

    /// The service did not accept `token`, so it is not used again.
    pub fn distrust(&self, token: &ApiKey) {
        self.change(|kept| {
            if let Some(tokens) = kept.tokens.as_mut().filter(|tokens| tokens.access == token.expose()) {
                tokens.expires_at = 0;
            }
        });
    }

    /// Ends the sign-in: on this Mac at once, and at the service if it can be reached. Blocks
    /// until it answers.
    pub fn sign_out(&self) {
        let ended = self.change(|kept| {
            kept.models.clear();
            Some((kept.registration.as_ref()?.client_id.clone(), kept.tokens.take()?.refresh))
        });
        let Some((client_id, refresh)) = ended else { return };
        let form = [("token", &*refresh), ("token_type_hint", "refresh_token"), ("client_id", &*client_id)];
        let answer = self
            .site()
            .directory()
            .and_then(|directory| self.site().listed(&directory, "revocation_endpoint"))
            .and_then(|address| self.site().post(&address, &form));
        if let Err(error) = answer {
            tracing::warn!(%error, "the sign-in was not ended at the service, where it runs out by itself");
        }
    }

    pub(super) fn site(&self) -> &Site {
        &self.0.site
    }

    /// What the service tells this Mac by. It is made once, and kept before it is used.
    pub(super) fn host_id(&self) -> Result<String, Unspecified> {
        let new = new_host_id()?;
        Ok(self.change(|kept| kept.host_id.get_or_insert(new).clone()))
    }

    pub(super) fn registration(&self) -> Option<Registration> {
        self.kept().registration.clone()
    }

    /// Keeps, or forgets, what the service knows this app by.
    pub(super) fn register(&self, registration: Option<Registration>) {
        self.change(|kept| kept.registration = registration);
    }

    /// The person signed in and got these `tokens`.
    pub(super) fn accept(&self, tokens: Tokens) {
        self.change(|kept| kept.tokens = Some(tokens));
    }

    /// The token, when it lasts longer than `to_spare` seconds.
    fn token_lasting(&self, to_spare: u64) -> Result<Option<ApiKey>, AccountError> {
        let kept = self.kept();
        let tokens = kept.tokens.as_ref().ok_or(AccountError::SignedOut)?;
        Ok((tokens.expires_at > now() + to_spare).then(|| ApiKey::new(&tokens.access)))
    }

    fn renew(&self) -> Result<ApiKey, AccountError> {
        let (registration, tokens) = {
            let kept = self.kept();
            (kept.registration.clone(), kept.tokens.clone())
        };
        let (Some(Registration { client_id, .. }), Some(spent)) = (registration, tokens) else {
            return Err(AccountError::SignedOut);
        };
        let answer = self.site().tokens(&[
            ("grant_type", "refresh_token"),
            ("client_id", &client_id),
            ("refresh_token", &spent.refresh),
            ("resource", RESOURCE),
        ]);
        let renewed = match answer {
            Ok(answer) => Some(
                Tokens::read(&answer)
                    .ok_or_else(|| AccountError::Unreachable("the answer has no tokens".to_owned()))?,
            ),
            Err(SiteError::Refused { code, .. }) if SPENT.contains(&&*code) => {
                tracing::warn!(code, "the sign-in to ChatGPT has ended");
                None
            }
            Err(error) => return Err(error.into()),
        };
        // The person may have signed out or in again since.
        let token = self.change(|kept| {
            if kept.tokens.as_ref() == Some(&spent) {
                kept.tokens = renewed;
            }
            kept.tokens.as_ref().map(|tokens| ApiKey::new(&tokens.access))
        });
        token.ok_or(AccountError::SignedOut)
    }

    fn kept(&self) -> MutexGuard<'_, Kept> {
        lock(&self.0.kept)
    }

    /// Changes what is kept, and has it saved before anybody sees it.
    fn change<T>(&self, change: impl FnOnce(&mut Kept) -> T) -> T {
        let mut kept = self.kept();
        let outcome = change(&mut kept);
        let saved = serde_json::to_string(&*kept).map_err(Into::into).and_then(|text| (self.0.save)(&text));
        if let Err(error) = saved {
            tracing::warn!(%error, "the sign-in to ChatGPT could not be saved, so it lasts until the app quits");
        }
        outcome
    }
}

/// A panic elsewhere leaves nothing half done behind these locks.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The time, in seconds since 1970.
pub(super) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// A random UUID, as the service wants it.
fn new_host_id() -> Result<String, Unspecified> {
    let mut bytes = [0_u8; 16];
    aws_lc_rs::rand::fill(&mut bytes)?;
    // Version 4, and the variant every such UUID has.
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let digits: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let [first, second, third, fourth, last] =
        [&digits[..8], &digits[8..12], &digits[12..16], &digits[16..20], &digits[20..]];
    Ok(format!("urn:uuid:{first}-{second}-{third}-{fourth}-{last}"))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::chatgpt::pretended::{Asked, Service};
    use serde_json::json;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// What was saved last.
    type Saved = Arc<Mutex<String>>;

    /// An account whose token runs out in `seconds`.
    pub fn signed_in(site: Site, seconds: u64) -> (Account, Saved) {
        let kept = json!({
            "registration": {
                "client_id": "oaiapp_1",
                "person": { "subject": "user_1", "email": "somebody@example.org" },
            },
            "tokens": { "access": "token_1", "refresh": "refresh_1", "expires_at": now() + seconds },
        });
        opened(site, Some(&kept.to_string()))
    }

    pub fn opened(site: Site, kept: Option<&str>) -> (Account, Saved) {
        let saved = Saved::default();
        let file = Arc::clone(&saved);
        let account = Account::at(site, kept, move |text| {
            text.clone_into(&mut lock(&file));
            Ok(())
        });
        (account, saved)
    }

    fn renewed(number: u32) -> Value {
        json!({ "access_token": format!("token_{number}"), "refresh_token": format!("refresh_{number}"),
            "token_type": "Bearer", "expires_in": 3600 })
    }

    fn token(account: &Account) -> Result<String, AccountError> {
        account.access_token().map(|token| token.expose().to_owned())
    }

    #[test]
    fn a_token_is_used_until_shortly_before_it_runs_out_and_the_next_pair_is_kept() {
        let service = Service::start(|_| (200, renewed(2)));
        let (account, _) = signed_in(service.site(), TO_SPARE + 60);
        assert_eq!(token(&account).as_deref(), Ok("token_1"));
        assert!(service.asked().is_empty());

        let (account, saved) = signed_in(service.site(), TO_SPARE - 60);
        assert_eq!(token(&account).as_deref(), Ok("token_2"));
        assert_eq!(token(&account).as_deref(), Ok("token_2"));
        let asked = service.asked();
        assert_eq!(asked.len(), 1, "the new one is used from then on");
        assert_eq!(asked[0].line, "POST /api/accounts/oauth/token");
        let form = asked[0].form();
        for (name, value) in [
            ("grant_type", "refresh_token"),
            ("client_id", "oaiapp_1"),
            ("refresh_token", "refresh_1"),
            ("resource", RESOURCE),
        ] {
            assert_eq!(form.get(name).map(String::as_str), Some(value), "{name}");
        }
        let (reopened, _) = opened(service.site(), Some(&lock(&saved)));
        assert_eq!(token(&reopened).as_deref(), Ok("token_2"));
        assert_eq!(reopened.email().as_deref(), Some("somebody@example.org"));
    }

    #[test]
    fn many_who_need_a_token_at_once_use_the_refresh_token_once() {
        let count = AtomicU32::new(1);
        let service = Service::start(move |_| (200, renewed(count.fetch_add(1, Ordering::SeqCst) + 1)));
        let (account, _) = signed_in(service.site(), 0);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| assert_eq!(token(&account).as_deref(), Ok("token_2")));
            }
        });
        assert_eq!(service.asked().len(), 1);
    }

    #[test]
    fn a_sign_in_ended_at_the_service_is_ended_here() {
        for code in SPENT {
            let service = Service::start(move |_| (400, json!({ "error": code })));
            let (account, saved) = signed_in(service.site(), 0);
            assert_eq!(token(&account), Err(AccountError::SignedOut), "{code}");
            assert!(!account.is_signed_in() && account.email().is_none());
            assert!(!lock(&saved).contains("refresh_1"));
            assert_eq!(token(&account), Err(AccountError::SignedOut));
            assert_eq!(service.asked().len(), 1, "a spent token is not sent again");
        }
    }

    #[test]
    fn a_service_that_does_not_answer_does_not_end_the_sign_in() {
        let service = Service::start(|_| (503, json!({})));
        let (account, _) = signed_in(service.site(), 60);
        assert_eq!(token(&account).as_deref(), Ok("token_1"), "it lasts a little longer");
        let (account, _) = signed_in(service.site(), 0);
        assert!(matches!(token(&account), Err(AccountError::Unreachable(_))));
        assert!(account.is_signed_in());
    }

    #[test]
    fn a_token_the_service_did_not_accept_is_replaced() {
        let service = Service::start(|_| (200, renewed(2)));
        let (account, _) = signed_in(service.site(), 3600);
        account.distrust(&ApiKey::new("an older one"));
        assert_eq!(token(&account).as_deref(), Ok("token_1"));
        account.distrust(&ApiKey::new("token_1"));
        assert_eq!(token(&account).as_deref(), Ok("token_2"));
    }

    #[test]
    fn signing_out_forgets_the_tokens_and_gives_them_back() {
        let service = Service::start(|asked: &Asked| match &*asked.line {
            "GET /.well-known/openid-configuration" => {
                (200, json!({ "revocation_endpoint": format!("http://{}/revoke", asked.host()) }))
            }
            _ => (200, json!({})),
        });
        let (account, saved) = signed_in(service.site(), 3600);
        account.sign_out();
        assert!(!account.is_signed_in() && token(&account) == Err(AccountError::SignedOut));
        let saved = lock(&saved).clone();
        assert!(!saved.contains("token_1") && !saved.contains("refresh_1"), "{saved}");
        assert!(saved.contains("oaiapp_1"), "the next sign-in is of the same app");
        let last = service.asked().pop().expect("a request");
        assert_eq!(last.line, "POST /revoke");
        assert_eq!(last.form()["token"], "refresh_1");
        account.sign_out();
        assert_eq!(service.asked().len(), 2, "there is nothing more to give back");
    }

    #[test]
    fn the_models_meant_for_people_are_listed_in_the_services_order() {
        let models = json!({ "models": [
            { "slug": "gpt-b", "display_name": "GPT B", "visibility": "list" },
            { "slug": "gpt-hidden", "display_name": "Hidden", "visibility": "hide" },
            { "slug": "gpt-a", "display_name": "GPT A", "visibility": "list" },
        ] });
        let service = Service::start(move |_| (200, models.clone()));
        let (account, saved) = signed_in(service.site(), 3600);
        assert!(account.models().is_empty());
        account.refresh_models().expect("a list");
        let slugs: Vec<_> = account.models().into_iter().map(|model| model.slug).collect();
        assert_eq!(slugs, ["gpt-b", "gpt-a"]);
        let asked = service.asked();
        assert_eq!(asked[0].line, "GET /v1/models");
        assert!(asked[0].head.to_lowercase().contains("authorization: bearer token_1"));
        assert!(lock(&saved).contains("GPT B"), "the menu has them at the next launch");
    }

    #[test]
    fn what_is_kept_can_be_missing_or_broken() {
        for text in [None, Some(""), Some("not json"), Some("{}"), Some("{\"tokens\":{}}")] {
            let (account, _) = opened(Site::default(), text);
            assert!(!account.is_signed_in(), "{text:?}");
        }
    }

    #[test]
    fn a_mac_keeps_its_name_and_it_is_a_uuid() {
        let (account, saved) = opened(Site::default(), None);
        let name = account.host_id().expect("a name");
        assert_eq!(account.host_id().as_ref(), Ok(&name));
        assert_eq!(opened(Site::default(), Some(&lock(&saved))).0.host_id().as_ref(), Ok(&name));
        let uuid = name.strip_prefix("urn:uuid:").expect("a uuid");
        let lengths: Vec<_> = uuid.split('-').map(str::len).collect();
        assert_eq!(lengths, [8, 4, 4, 4, 12]);
        assert_eq!(&uuid[14..15], "4");
        assert_ne!(Ok(name), new_host_id());
    }

    #[test]
    fn nothing_secret_is_seen_in_a_log() {
        let (account, _) = signed_in(Site::default(), 3600);
        assert_eq!(format!("{account:?}"), "Account { is_signed_in: true, .. }");
    }
}
