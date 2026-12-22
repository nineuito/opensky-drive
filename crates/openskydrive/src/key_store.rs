//! The API key the app keeps for itself, in the login keychain.
//!
//! The item is written and read through Security.framework by this app, so the keychain ties
//! it to the app's signature: another program has to ask the person before it can read it.

use osd_engine::provider::Provider;
use security_framework::passwords::{get_generic_password, set_generic_password};

/// Keychain service of the app's own items.
const SERVICE: &str = "dev.openskydrive.app";

/// `errSecItemNotFound`: there is no such item.
const ITEM_NOT_FOUND: i32 = -25300;

/// Keychain account of the item for `provider`'s key.
fn account(provider: Provider) -> &'static str {
    match provider {
        Provider::Anthropic => "anthropic-api-key",
        Provider::OpenAi => "openai-api-key",
    }
}

/// Stores `key` as the one for `provider`, replacing an earlier one.
///
/// # Errors
/// Returns the keychain's message if the item cannot be written.
pub fn store(provider: Provider, key: &str) -> Result<(), String> {
    set_generic_password(SERVICE, account(provider), key.as_bytes()).map_err(|error| error.to_string())
}

/// The stored key for `provider`, or `None` when there is none or it cannot be read. A failure
/// other than a missing item is logged, without the key.
pub fn load(provider: Provider) -> Option<String> {
    match get_generic_password(SERVICE, account(provider)) {
        Ok(bytes) => String::from_utf8(bytes).ok().filter(|key| !key.trim().is_empty()),
        Err(error) => {
            if error.code() != ITEM_NOT_FOUND {
                tracing::warn!(%error, "the stored API key could not be read");
            }
            None
        }
    }
}
