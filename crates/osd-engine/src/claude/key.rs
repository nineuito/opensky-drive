//! Asking whether an Anthropic API key is accepted.

use crate::key_check::{KeyCheck, TIMEOUT};
use crate::local::Failure;
use crate::realtime::ApiKey;
use anthropic::Client;
use anthropic::types::models::ModelListParams;

/// Asks the service about `api_key` with a request that costs nothing. Blocks until it
/// answers, for at most a few seconds. Must not be called from asynchronous code.
pub fn check_key(api_key: &ApiKey) -> KeyCheck {
    // A key never has any other characters, and these cannot be sent.
    if api_key.is_empty() || !api_key.expose().bytes().all(|byte| byte.is_ascii_graphic()) {
        return KeyCheck::Refused;
    }
    let client = match Client::builder().api_key(api_key.expose()).build() {
        Ok(client) => client,
        Err(error) => return KeyCheck::Unknown(error.to_string()),
    };
    match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime.block_on(ask(&client)),
        Err(error) => KeyCheck::Unknown(error.to_string()),
    }
}

async fn ask(client: &Client) -> KeyCheck {
    let answer = client.models().list(ModelListParams::new().limit(1)).into_future();
    match tokio::time::timeout(TIMEOUT, answer).await {
        Ok(Ok(_)) => KeyCheck::Accepted,
        Ok(Err(error)) => match Failure::from(&error.into()) {
            Failure::InvalidKey => KeyCheck::Refused,
            failure => KeyCheck::Unknown(failure.to_string()),
        },
        Err(_) => KeyCheck::Unknown("the service took too long to answer".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::ask;
    use crate::key_check::KeyCheck;
    use anthropic::Client;
    use anthropic::transport::mock::{InstantSleep, MockHttpClient};
    use serde_json::{Value, json};

    async fn verdict(status: u16, body: Value) -> KeyCheck {
        let mock = MockHttpClient::new();
        // A failure that may pass is tried again before it is reported.
        for _ in 0..4 {
            mock.push_json(status, body.to_string());
        }
        let client = Client::builder()
            .api_key("test")
            .http_client(mock)
            .async_sleep(InstantSleep::new())
            .build()
            .expect("a client");
        ask(&client).await
    }

    fn error(kind: &str) -> Value {
        json!({ "type": "error", "error": { "type": kind, "message": "no" } })
    }

    #[tokio::test]
    async fn only_a_key_the_service_does_not_know_is_refused() {
        let models = json!({ "data": [], "has_more": false, "first_id": null, "last_id": null });
        assert_eq!(verdict(200, models).await, KeyCheck::Accepted);
        assert_eq!(verdict(401, error("authentication_error")).await, KeyCheck::Refused);
        for (status, kind) in
            [(403, "permission_error"), (429, "rate_limit_error"), (529, "overloaded_error")]
        {
            assert!(matches!(verdict(status, error(kind)).await, KeyCheck::Unknown(_)), "{status}");
        }
    }
}
