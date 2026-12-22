//! The addresses of OpenAI's services and the plain requests to them.

use crate::realtime::ApiKey;
use serde_json::Value;
use std::time::Duration;
use ureq::http::{Response, StatusCode};
use ureq::{Agent, Body};

/// How long one request may take.
const TIMEOUT: Duration = Duration::from_secs(15);

/// Where the services are. Only tests have them on this Mac.
#[derive(Debug, Clone)]
pub struct Site {
    /// Where the person signs in; also the issuer of what says who they are.
    pub sign_in: String,
    /// Where the models are.
    pub api: String,
    agent: Agent,
}

/// Why a request came to nothing.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SiteError {
    /// There was no answer, or none to go by. It may work later.
    #[error("no answer: {0}")]
    Unreachable(String),
    /// The service said no, with this code.
    #[error("refused with {status}: {code}")]
    Refused {
        /// The HTTP status.
        status: u16,
        /// The service's word for the reason.
        code: String,
    },
}

impl Default for Site {
    fn default() -> Self {
        Self::new("https://auth.openai.com", "https://api.openai.com/v1")
    }
}

impl Site {
    /// The services at these addresses.
    pub fn new(sign_in: &str, api: &str) -> Self {
        let agent = Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            // Codes and tokens only ever go to the addresses named here.
            .max_redirects(0)
            .http_status_as_error(false)
            .build()
            .into();
        Self { sign_in: sign_in.to_owned(), api: api.to_owned(), agent }
    }

    /// Where the person allows the app to use their plan.
    pub fn authorization(&self) -> String {
        format!("{}/api/accounts/authorize", self.sign_in)
    }

    /// Asks for tokens.
    pub fn tokens(&self, form: &[(&str, &str)]) -> Result<Value, SiteError> {
        self.post(&format!("{}/api/accounts/oauth/token", self.sign_in), form)
    }

    /// What the service says of itself: where its keys are and where a token is given back.
    pub fn directory(&self) -> Result<Value, SiteError> {
        self.get(&format!("{}/.well-known/openid-configuration", self.sign_in), None)
    }

    /// An address from the service's `directory`, if it is one of its own.
    pub fn listed(&self, directory: &Value, name: &str) -> Result<String, SiteError> {
        let address = directory[name].as_str().unwrap_or_default();
        if !address.starts_with(&format!("{}/", self.sign_in)) {
            return Err(SiteError::Unreachable(format!("the service does not say where its {name} is")));
        }
        Ok(address.to_owned())
    }

    /// Reads what is at `address`.
    pub fn get(&self, address: &str, token: Option<&ApiKey>) -> Result<Value, SiteError> {
        let mut request = self.agent.get(address);
        if let Some(token) = token {
            request = request.header("Authorization", format!("Bearer {}", token.expose()));
        }
        answer(request.call())
    }

    /// Sends `form` to `address`.
    pub fn post(&self, address: &str, form: &[(&str, &str)]) -> Result<Value, SiteError> {
        answer(self.agent.post(address).send_form(form.iter().copied()))
    }
}

fn answer(answer: Result<Response<Body>, ureq::Error>) -> Result<Value, SiteError> {
    // Only the kind of a failure is told: its text can hold a part of the request.
    let mut answer = answer.map_err(|error| {
        SiteError::Unreachable(match error {
            ureq::Error::Timeout(_) => "it took too long".to_owned(),
            _ => "no connection".to_owned(),
        })
    })?;
    let status = answer.status();
    let body = answer.body_mut().read_json::<Value>();
    if status.is_success() {
        // Giving a token back is answered with nothing.
        return Ok(body.unwrap_or_default());
    }
    if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS {
        return Err(SiteError::Unreachable(format!("the service answered {}", status.as_u16())));
    }
    let code = body.map(|body| code(&body).to_owned()).unwrap_or_default();
    Err(SiteError::Refused { status: status.as_u16(), code })
}

/// The service's word for what went wrong, which comes in one of two forms.
fn code(body: &Value) -> &str {
    let error = &body["error"];
    error.as_str().or_else(|| error["code"].as_str()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{Site, SiteError, code};
    use crate::chatgpt::pretended::Service;
    use serde_json::json;

    #[test]
    fn a_refusal_is_told_by_its_code_and_a_busy_service_as_one_that_may_answer_later() {
        for (status, body, expected) in [
            (
                400,
                json!({ "error": "invalid_grant" }),
                SiteError::Refused { status: 400, code: "invalid_grant".to_owned() },
            ),
            (
                401,
                json!({ "error": { "code": "token_expired", "message": "secret" } }),
                SiteError::Refused { status: 401, code: "token_expired".to_owned() },
            ),
            (503, json!({}), SiteError::Unreachable("the service answered 503".to_owned())),
            (429, json!({}), SiteError::Unreachable("the service answered 429".to_owned())),
        ] {
            let service = Service::start(move |_| (status, body.clone()));
            assert_eq!(service.site().tokens(&[("a", "b")]), Err(expected));
        }
    }

    #[test]
    fn a_service_that_is_not_there_is_unreachable() {
        let nowhere = Site::new("http://127.0.0.1:9", "http://127.0.0.1:9");
        assert_eq!(nowhere.directory(), Err(SiteError::Unreachable("no connection".to_owned())));
    }

    #[test]
    fn only_an_address_of_the_service_itself_is_taken_from_its_directory() {
        let site = Site::default();
        let directory = json!({
            "jwks_uri": "https://auth.openai.com/keys",
            "revocation_endpoint": "https://auth.openai.com.example.org/revoke",
        });
        assert_eq!(site.listed(&directory, "jwks_uri").as_deref(), Ok("https://auth.openai.com/keys"));
        assert!(site.listed(&directory, "revocation_endpoint").is_err());
        assert!(site.listed(&directory, "token_endpoint").is_err());
    }

    #[test]
    fn an_answer_without_a_code_has_none() {
        assert_eq!(code(&json!({ "detail": "no" })), "");
    }
}
