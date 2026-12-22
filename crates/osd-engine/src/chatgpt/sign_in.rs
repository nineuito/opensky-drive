//! Signing in: the person allows it in their browser, which then comes back to this Mac with a
//! code that is exchanged for tokens.

use super::account::{Account, AccountError, RESOURCE, Registration, Tokens, now};
use super::identity::{self, Expected};
use super::site::{Site, SiteError};
use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::error::Unspecified;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use std::io::{BufRead as _, BufReader, ErrorKind, Read as _, Write as _};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use url::Url;

/// What the app is called on the page where the person allows it.
const APP_NAME: &str = "OpenSkyDrive";
/// What the service calls an app it does not know yet.
const NEW_APP: &str = "dynamic_agent_client";
/// Who the person is, and the use of their plan.
const SCOPES: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
/// The permission without which the others are of no use.
const PLAN_USE: &str = "chatgpt.tokens.use.direct";
/// Where on this Mac the browser comes back to.
const CALLBACK: &str = "/auth/callback";

/// How long the person has to come back from the browser.
const PATIENCE: Duration = Duration::from_mins(30);
/// How often it is checked whether they still want to.
const LOOK_EVERY: Duration = Duration::from_millis(100);
/// How long a browser may take to say what it wants.
const READ_TIMEOUT: Duration = Duration::from_secs(5);
/// The longest request that is read.
const LONGEST_REQUEST: u64 = 16 * 1024;

const PAGE: &str = include_str!("sign_in.html");
/// Takes the code out of the address the browser remembers.
const SCRIPT: &str = "history.replaceState(null, \"\", \"/\");";

/// Why nobody is signed in after all.
#[derive(Debug, thiserror::Error)]
pub enum SignInError {
    /// The person did not finish it.
    #[error("the sign-in was not finished in the browser")]
    GivenUp,
    /// The person said no.
    #[error("OpenSkyDrive was not allowed to use your ChatGPT plan")]
    Declined,
    /// The account was named, but not allowed for this use.
    #[error("the use of your ChatGPT plan was not allowed for this account")]
    WithoutPlan,
    /// It was not the account that signed in before.
    #[error("that is another ChatGPT account than before; sign in once more to use it")]
    OtherAccount,
    /// The service did not go along.
    #[error("the sign-in did not work: {0}")]
    Service(String),
    /// This Mac could not wait for the browser.
    #[error("this Mac could not wait for the browser: {0}")]
    Listener(#[from] std::io::Error),
}

impl From<SiteError> for SignInError {
    fn from(error: SiteError) -> Self {
        Self::Service(AccountError::from(error).to_string())
    }
}

impl From<Unspecified> for SignInError {
    fn from(_: Unspecified) -> Self {
        Self::Service("this Mac gives no random numbers".to_owned())
    }
}

/// One way through the browser and back.
#[derive(Debug)]
struct Attempt {
    /// Comes back with the browser, so that nobody else can.
    state: String,
    /// Comes back in what says who the person is.
    nonce: String,
    /// Shows that the code is exchanged by the one who asked for it.
    verifier: String,
    port: u16,
}

/// What the browser brought back.
#[derive(Debug, PartialEq, Eq)]
struct Callback {
    code: String,
    client_id: Option<String>,
}

impl Account {
    /// Signs the person in. `open` shows an address in their browser. Blocks until they come
    /// back from there, unless they no longer want to (`is_wanted`) or never do.
    ///
    /// # Errors
    /// Returns an error when nobody is signed in after all. An earlier sign-in then stays.
    pub fn sign_in(&self, open: impl FnOnce(&str), is_wanted: impl Fn() -> bool) -> Result<(), SignInError> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let attempt = Arc::new(Attempt::new(listener.local_addr()?.port())?);
        let known = self.registration();
        open(attempt.address(self.site(), &self.host_id()?, known.as_ref()).as_str());
        let callback = attempt.wait(&listener, is_wanted)?;
        drop(listener);

        let known = match (known, callback.client_id) {
            (Some(known), given) if given.as_ref().is_none_or(|given| *given == known.client_id) => known,
            (None, Some(client_id)) if client_id != NEW_APP => {
                let new = Registration { client_id, person: None };
                // Kept before the code is used: the service knows the app by it from now on, even
                // if the rest does not work.
                self.register(Some(new.clone()));
                new
            }
            _ => return Err(SignInError::Service("the service gave this app no name".to_owned())),
        };
        let answer = self.site().tokens(&[
            ("grant_type", "authorization_code"),
            ("client_id", &known.client_id),
            ("code", &callback.code),
            ("code_verifier", &attempt.verifier),
            ("redirect_uri", &attempt.redirect()),
            ("resource", RESOURCE),
        ])?;
        let directory = self.site().directory()?;
        let keys = self.site().get(&self.site().listed(&directory, "jwks_uri")?, None)?;
        let expected = Expected {
            issuer: &self.site().sign_in,
            client_id: &known.client_id,
            nonce: &attempt.nonce,
            now: now(),
        };
        let person = identity::person(answer["id_token"].as_str().unwrap_or_default(), &keys, expected)
            .map_err(|reason| SignInError::Service(format!("the proof of who you are: {reason}")))?;
        if known.person.is_some_and(|before| before.subject != person.subject) {
            // The name the service gave this app belongs to the account before.
            self.register(None);
            return Err(SignInError::OtherAccount);
        }
        if !answer["scope"].as_str().unwrap_or_default().split_whitespace().any(|scope| scope == PLAN_USE) {
            return Err(SignInError::WithoutPlan);
        }
        let tokens = Tokens::read(&answer)
            .ok_or_else(|| SignInError::Service("the service sent no tokens".to_owned()))?;
        self.register(Some(Registration { client_id: known.client_id, person: Some(person) }));
        self.accept(tokens);
        if let Err(error) = self.refresh_models() {
            tracing::warn!(%error, "the models of the plan are not known yet");
        }
        Ok(())
    }
}

impl Attempt {
    fn new(port: u16) -> Result<Self, Unspecified> {
        Ok(Self { state: random_text()?, nonce: random_text()?, verifier: random_text()?, port })
    }

    /// Where the browser comes back to.
    fn redirect(&self) -> String {
        format!("http://127.0.0.1:{}{CALLBACK}", self.port)
    }

    /// The page on which the person allows it.
    fn address(&self, site: &Site, host_id: &str, known: Option<&Registration>) -> String {
        let challenge = URL_SAFE_NO_PAD.encode(digest(&SHA256, self.verifier.as_bytes()));
        let redirect = self.redirect();
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        form.extend_pairs([
            ("client_id", known.map_or(NEW_APP, |known| &known.client_id)),
            ("ext_agent_host_id", host_id),
            ("response_type", "code"),
            ("redirect_uri", &redirect),
            ("scope", SCOPES),
            ("resource", RESOURCE),
            ("state", &self.state),
            ("nonce", &self.nonce),
            ("code_challenge_method", "S256"),
            ("code_challenge", &challenge),
        ]);
        match known {
            None => {
                form.append_pair("agent_name_hint", APP_NAME);
            }
            Some(Registration { person: Some(person), .. }) => {
                form.extend_pairs(person.email.as_ref().map(|email| ("login_hint", email)));
            }
            // They named their account but did not allow the use of its plan: they are asked again.
            Some(_) => {
                form.append_pair("prompt", "consent");
            }
        }
        format!("{}?{}", site.authorization(), form.finish())
    }

    /// Waits for the browser to come back.
    fn wait(
        self: &Arc<Self>,
        listener: &TcpListener,
        is_wanted: impl Fn() -> bool,
    ) -> Result<Callback, SignInError> {
        listener.set_nonblocking(true)?;
        let deadline = Instant::now() + PATIENCE;
        let (found, outcomes) = mpsc::channel();
        while is_wanted() && Instant::now() < deadline {
            match listener.accept() {
                // On a thread of its own: browsers also open connections they then say nothing on.
                Ok((stream, _)) => {
                    let (attempt, found) = (Arc::clone(self), found.clone());
                    std::thread::spawn(move || {
                        if let Some(outcome) = attempt.receive(stream) {
                            // Only the first one is waited for.
                            let _ = found.send(outcome);
                        }
                    });
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                Err(error) => return Err(error.into()),
            }
            if let Ok(outcome) = outcomes.recv_timeout(LOOK_EVERY) {
                return outcome;
            }
        }
        Err(SignInError::GivenUp)
    }

    /// Reads one request and answers it. `None` when it is not the browser coming back.
    fn receive(&self, mut stream: TcpStream) -> Option<Result<Callback, SignInError>> {
        let head = read_head(&stream).ok()?;
        let outcome = self.outcome(&head);
        let (status, page) = match &outcome {
            None => ("404 Not Found", String::new()),
            Some(Ok(_)) => ("200 OK", page("You are signed in", "OpenSkyDrive goes on from here.")),
            Some(Err(_)) => ("200 OK", page("You are not signed in", "OpenSkyDrive says why.")),
        };
        let script = STANDARD.encode(digest(&SHA256, SCRIPT.as_bytes()));
        let written = write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
             Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; script-src 'sha256-{script}'\r\n\
             Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{page}",
            page.len()
        );
        if let Err(error) = written {
            tracing::debug!(%error, "the browser did not wait for the page");
        }
        outcome
    }

    /// What a request says. `None` when it is not the browser coming back from this attempt.
    fn outcome(&self, head: &str) -> Option<Result<Callback, SignInError>> {
        let mut lines = head.lines();
        let path = lines.next()?.strip_prefix("GET ")?.split(' ').next()?;
        let own = format!("127.0.0.1:{}", self.port);
        let mut headers = lines.filter_map(|line| line.split_once(':'));
        let is_for_this_mac =
            headers.any(|(name, value)| name.eq_ignore_ascii_case("host") && value.trim() == own);
        let address = Url::parse(&format!("http://{own}{path}")).ok()?;
        if !is_for_this_mac || address.path() != CALLBACK {
            return None;
        }
        let value = |name: &str| {
            let mut found = address.query_pairs().filter(|(key, _)| key == name).map(|(_, value)| value);
            found.next().filter(|_| found.next().is_none()).map(|value| value.into_owned())
        };
        if value("state")? != self.state {
            return None;
        }
        Some(match (value("error"), value("code")) {
            (Some(error), _) if error == "access_denied" => Err(SignInError::Declined),
            (Some(error), _) => Err(SignInError::Service(error.chars().take(100).collect())),
            (None, Some(code)) => Ok(Callback { code, client_id: value("client_id") }),
            (None, None) => Err(SignInError::Service("the browser brought no code".to_owned())),
        })
    }
}

/// The page the person sees when they come back.
fn page(title: &str, text: &str) -> String {
    PAGE.replace("{title}", title).replace("{text}", text).replace("{script}", SCRIPT)
}

/// The head of a request.
fn read_head(stream: &TcpStream) -> std::io::Result<String> {
    // It is as impatient as the listener it came from.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(READ_TIMEOUT))?;
    let mut reader = BufReader::new(stream.take(LONGEST_REQUEST));
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        if reader.read_line(&mut head)? == 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
    }
    Ok(head)
}

/// A word nobody can guess.
fn random_text() -> Result<String, Unspecified> {
    let mut bytes = [0; 32];
    aws_lc_rs::rand::fill(&mut bytes)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chatgpt::account::tests::opened;
    use crate::chatgpt::identity::tests::Signer;
    use crate::chatgpt::pretended::{Asked, Service};
    use serde_json::json;
    use std::collections::HashMap;
    use std::sync::{Mutex, PoisonError};

    /// What the person does on the page of the service.
    #[derive(Clone)]
    struct Browser {
        /// What it comes back with besides the state.
        brings: Vec<(&'static str, &'static str)>,
        /// The person who signs in, and what they allow.
        subject: &'static str,
        scope: &'static str,
    }

    const ALLOWS: Browser = Browser { brings: Vec::new(), subject: "user_1", scope: SCOPES };

    impl Browser {
        fn bringing(brings: &[(&'static str, &'static str)]) -> Self {
            Self { brings: brings.to_vec(), ..ALLOWS }
        }
    }

    /// A service that lets people in, and the browser between it and the app.
    struct World {
        service: Service,
        /// The word the attempt under way was started with.
        nonce: Arc<Mutex<String>>,
        /// Who signs in and what they allow.
        browser: Arc<Mutex<Browser>>,
    }

    impl World {
        fn new() -> Self {
            let nonce = Arc::new(Mutex::new(String::new()));
            let browser = Arc::new(Mutex::new(ALLOWS));
            let (signer, asked_nonce, person) = (Signer::new(), Arc::clone(&nonce), Arc::clone(&browser));
            let service = Service::start(move |asked: &Asked| {
                let host = format!("http://{}", asked.host());
                let answer = match &*asked.line {
                    "GET /.well-known/openid-configuration" => json!({ "jwks_uri": format!("{host}/keys") }),
                    "GET /keys" => signer.keys(),
                    "GET /v1/models" => json!({ "models": [
                        { "slug": "gpt-a", "display_name": "GPT A", "visibility": "list" }] }),
                    _ => {
                        let person = held(&person);
                        let claims = json!({ "iss": host, "aud": asked.form()["client_id"], "sub": person.subject,
                            "nonce": *held(&asked_nonce), "exp": now() + 600, "email": "a+b@example.org" });
                        let token = signer.sign(&json!({ "alg": "RS256", "kid": "new" }), &claims);
                        json!({ "access_token": "token_1", "refresh_token": "refresh_1", "expires_in": 3600,
                            "id_token": token, "scope": person.scope })
                    }
                };
                (200, answer)
            });
            Self { service, nonce, browser }
        }

        /// Signs in with `browser`. Returns what the page was asked with and what came of it.
        fn sign_in(
            &self,
            account: &Account,
            browser: Browser,
        ) -> (HashMap<String, String>, Result<(), SignInError>) {
            *held(&self.browser) = browser.clone();
            let mut asked = HashMap::new();
            let open = |address: &str| {
                asked = Url::parse(address).expect("an address").query_pairs().into_owned().collect();
                held(&self.nonce).clone_from(&asked["nonce"]);
                let (redirect, state) = (asked["redirect_uri"].clone(), asked["state"].clone());
                std::thread::spawn(move || {
                    let mut back = Url::parse(&redirect).expect("an address");
                    back.query_pairs_mut().extend_pairs(&browser.brings).append_pair("state", &state);
                    assert!(visit(&back).contains("OpenSkyDrive"));
                });
            };
            let outcome = account.sign_in(open, || true);
            (asked, outcome)
        }
    }

    fn held<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What a browser gets from `address`.
    fn visit(address: &Url) -> String {
        let host = format!("127.0.0.1:{}", address.port().expect("a port"));
        let mut stream = TcpStream::connect(&host).expect("a connection");
        let path = &address[url::Position::BeforePath..];
        write!(stream, "GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n").expect("a request");
        let mut answer = String::new();
        stream.read_to_string(&mut answer).expect("an answer");
        answer
    }

    const NEW: [(&str, &str); 2] = [("code", "code_1"), ("client_id", "oaiapp_1")];

    #[test]
    fn a_person_signs_in_and_the_next_time_as_the_same_app() {
        let world = World::new();
        let (account, _) = opened(world.service.site(), None);
        let (asked, outcome) = world.sign_in(&account, Browser::bringing(&NEW));
        assert!(outcome.is_ok(), "{outcome:?}");
        assert!(account.is_signed_in());
        assert_eq!(account.email().as_deref(), Some("a+b@example.org"));
        assert_eq!(account.models()[0].name, "GPT A");
        for (name, value) in [
            ("client_id", NEW_APP),
            ("agent_name_hint", APP_NAME),
            ("response_type", "code"),
            ("scope", SCOPES),
            ("resource", RESOURCE),
            ("code_challenge_method", "S256"),
        ] {
            assert_eq!(asked[name], value, "{name}");
        }
        assert!(asked["redirect_uri"].starts_with("http://127.0.0.1:"));
        assert!(!asked.contains_key("login_hint") && !asked.contains_key("prompt"));

        let exchange = world.service.asked()[0].form();
        assert_eq!((&*exchange["code"], &*exchange["client_id"]), ("code_1", "oaiapp_1"));
        assert_eq!(exchange["redirect_uri"], asked["redirect_uri"]);
        let challenge = URL_SAFE_NO_PAD.encode(digest(&SHA256, exchange["code_verifier"].as_bytes()));
        assert_eq!(challenge, asked["code_challenge"]);

        account.sign_out();
        let (again, outcome) = world.sign_in(&account, Browser::bringing(&[("code", "code_2")]));
        assert!(outcome.is_ok() && account.is_signed_in(), "{outcome:?}");
        assert_eq!((&*again["client_id"], &*again["login_hint"]), ("oaiapp_1", "a+b@example.org"));
        assert_eq!(again["ext_agent_host_id"], asked["ext_agent_host_id"]);
        assert!(!again.contains_key("agent_name_hint") && !again.contains_key("prompt"));
        assert_ne!(again["state"], asked["state"]);
        assert_ne!(again["nonce"], asked["nonce"]);
    }

    #[test]
    fn a_person_who_says_no_is_not_signed_in() {
        let world = World::new();
        let (account, _) = opened(world.service.site(), None);
        let (_, outcome) = world.sign_in(&account, Browser::bringing(&[("error", "access_denied")]));
        assert!(matches!(outcome, Err(SignInError::Declined)), "{outcome:?}");
        assert!(!account.is_signed_in() && world.service.asked().is_empty());
    }

    #[test]
    fn an_account_without_the_use_of_its_plan_is_asked_for_it_the_next_time() {
        let world = World::new();
        let (account, _) = opened(world.service.site(), None);
        let without = Browser { scope: "openid email", ..Browser::bringing(&NEW) };
        let (_, outcome) = world.sign_in(&account, without);
        assert!(matches!(outcome, Err(SignInError::WithoutPlan)), "{outcome:?}");
        assert!(!account.is_signed_in());
        let (asked, outcome) = world.sign_in(&account, Browser::bringing(&NEW));
        assert!(outcome.is_ok(), "{outcome:?}");
        assert_eq!((&*asked["client_id"], &*asked["prompt"]), ("oaiapp_1", "consent"));
    }

    #[test]
    fn another_account_gets_an_app_of_its_own() {
        let world = World::new();
        let (account, _) = opened(world.service.site(), None);
        world.sign_in(&account, Browser::bringing(&NEW)).1.expect("signed in");
        let other = Browser { subject: "user_2", ..Browser::bringing(&NEW) };
        let (_, outcome) = world.sign_in(&account, other.clone());
        assert!(matches!(outcome, Err(SignInError::OtherAccount)), "{outcome:?}");
        let brings = vec![("code", "code_3"), ("client_id", "oaiapp_2")];
        let (asked, outcome) = world.sign_in(&account, Browser { brings, ..other });
        assert!(outcome.is_ok(), "{outcome:?}");
        assert_eq!(asked["client_id"], NEW_APP);
        assert_eq!(account.registration().map(|known| known.client_id).as_deref(), Some("oaiapp_2"));
    }

    #[test]
    fn an_app_the_service_did_not_name_or_named_anew_is_not_signed_in() {
        let world = World::new();
        let (account, _) = opened(world.service.site(), None);
        for brings in [&[("code", "code_1")][..], &[("code", "code_1"), ("client_id", NEW_APP)]] {
            let (_, outcome) = world.sign_in(&account, Browser::bringing(brings));
            assert!(matches!(outcome, Err(SignInError::Service(_))), "{outcome:?}");
        }
        world.sign_in(&account, Browser::bringing(&NEW)).1.expect("signed in");
        let changed = Browser::bringing(&[("code", "code_1"), ("client_id", "oaiapp_9")]);
        let (_, outcome) = world.sign_in(&account, changed);
        assert!(matches!(outcome, Err(SignInError::Service(_))), "{outcome:?}");
        assert!(account.is_signed_in(), "the earlier sign-in stays");
    }

    #[test]
    fn only_the_browser_coming_back_from_this_attempt_is_listened_to() {
        let attempt = Attempt::new(4711).expect("random numbers");
        let head = |path: &str, host: &str| format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n");
        let path = format!("{CALLBACK}?code=c&state={}", attempt.state);
        let found = attempt.outcome(&head(&path, "127.0.0.1:4711"));
        assert_eq!(
            found.and_then(Result::ok),
            Some(Callback { code: "c".to_owned(), client_id: None }),
            "the real one"
        );
        for (path, host) in [
            (path.as_str(), "localhost:4711"),
            (path.as_str(), "example.org"),
            (&path.replace(CALLBACK, "/other"), "127.0.0.1:4711"),
            (&format!("{CALLBACK}?code=c&state=guess"), "127.0.0.1:4711"),
            (&format!("{path}&state=guess"), "127.0.0.1:4711"),
            (&format!("{CALLBACK}?code=c"), "127.0.0.1:4711"),
            ("/favicon.ico", "127.0.0.1:4711"),
        ] {
            assert!(attempt.outcome(&head(path, host)).is_none(), "{path} {host}");
        }
        let post = head(&path, "127.0.0.1:4711").replace("GET", "POST");
        assert!(attempt.outcome(&post).is_none());
    }

    #[test]
    fn a_silent_connection_does_not_hold_up_the_browser_and_giving_up_ends_the_wait() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a port");
        let port = listener.local_addr().expect("an address").port();
        let attempt = Arc::new(Attempt::new(port).expect("random numbers"));
        let _silent = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).expect("a connection");
        let address = format!("http://127.0.0.1:{port}{CALLBACK}?code=c&state={}", attempt.state);
        std::thread::spawn(move || visit(&Url::parse(&address).expect("an address")));
        assert_eq!(attempt.wait(&listener, || true).expect("the browser").code, "c");
        assert!(matches!(attempt.wait(&listener, || false), Err(SignInError::GivenUp)));
    }

    #[test]
    fn the_page_has_everything_filled_in_and_drops_the_code_from_its_address() {
        let page = page("You are signed in", "OpenSkyDrive goes on from here.");
        assert!(page.contains("You are signed in") && page.contains(SCRIPT));
        for placeholder in ["{title}", "{text}", "{script}"] {
            assert!(!page.contains(placeholder), "{placeholder}");
        }
    }
}
