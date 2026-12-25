//! What lets requests in to the GPT models.

use super::account::{Account, AccountError};
use super::site::Site;
use crate::realtime::ApiKey;

/// The way in, and with it who pays.
#[derive(Debug, Clone)]
pub enum Entry {
    /// The person's sign-in to ChatGPT, for the models of their plan.
    Plan(Account),
    /// The person's OpenAI API key, which each request is billed to, and where it is taken.
    Key(ApiKey, Site),
}

impl Entry {
    /// Where the models are.
    pub fn api(&self) -> &str {
        match self {
            Self::Plan(account) => &account.site().api,
            Self::Key(_, site) => &site.api,
        }
    }

    /// What lets the next request in. Blocks while the one of a plan is renewed.
    ///
    /// # Errors
    /// Returns an error when nobody is signed in or the service does not give one.
    pub fn token(&self) -> Result<ApiKey, AccountError> {
        match self {
            Self::Plan(account) => account.access_token(),
            Self::Key(key, _) => Ok(key.clone()),
        }
    }

    /// The service did not accept `token`, so it is not used again where there can be another one.
    pub fn distrust(&self, token: &ApiKey) {
        if let Self::Plan(account) = self {
            account.distrust(token);
        }
    }

    /// True when each request costs money, and not a part of the person's ChatGPT plan.
    pub fn is_paid_by_use(&self) -> bool {
        matches!(self, Self::Key(..))
    }
}
