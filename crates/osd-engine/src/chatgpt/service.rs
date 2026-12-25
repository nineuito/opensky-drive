//! The requests to a GPT model through OpenAI's Responses API.
//!
//! They all go over one connection. As long as it is open the service remembers the last response
//! on each of its lanes, so a request says only what is new since the response it goes on from.
//! Nothing can be called off there: a reply nobody wants any more is written to its end, and the
//! next request takes another lane.

use super::account::AccountError;
use super::entry::Entry;
use super::translation::{Translator, failure, items, preamble};
use crate::local::{Event, Failure, Kept, Reading, Request};
use crate::protocol::{SessionSettings, own_tools};
use crate::realtime::ApiKey;
use anthropic::types::beta::messages::BetaMessageThreadParam;
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use std::time::{Duration, SystemTime};
use tokio::net::TcpStream;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use tokio::time::{Instant, timeout, timeout_at};
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async_with_config};

/// How long to wait for a connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the service may take to show a sign of life after something was sent to it. It does
/// so at once, so a longer silence means that the connection is gone.
const SILENCE_TIMEOUT: Duration = Duration::from_secs(4);
/// How many bytes are on their way for a millisecond, at least. The sign of life comes after them.
const SLOWEST_UPLOAD: usize = 100;
/// How often a sign of life is asked for.
const PING_EVERY: Duration = Duration::from_secs(15);
/// The Mac slept if nothing was heard for this long by the clock on the wall, and the service has
/// given up the connection since.
const SLEPT: Duration = Duration::from_secs(40);
/// The service closes a connection after an hour. One that old is replaced before it is needed.
const OLD: Duration = Duration::from_mins(50);
/// The lane the instructions are read on. The response there is what conversations begin from.
const INSTRUCTIONS_LANE: &str = "instructions";
/// The most lanes for replies. The service takes one more.
const MOST_LANES: usize = 31;
/// What the service files its copies of the instructions under.
const CACHE_KEY: &str = "openskydrive";
/// The status with which the service does not accept a token.
const UNAUTHORIZED: u16 = 401;

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// The way to one model, with the instructions and tools it always gets.
#[derive(Debug, Clone)]
pub struct Service {
    orders: UnboundedSender<Order>,
}

/// What the task that owns the connection is asked for.
#[derive(Debug)]
enum Order {
    /// Be ready for a request, and say when that is so.
    GetReady(Option<oneshot::Sender<Result<(), Failure>>>),
    Answer(Question),
}

/// A request that waits for its reply.
#[derive(Debug)]
struct Question {
    input: Vec<Value>,
    /// The response it goes on from. Without one it is a whole conversation.
    previous: Option<String>,
    reader: UnboundedSender<Event>,
}

impl Service {
    /// A conversation is remembered as long as the connection lasts, and what was read of it for
    /// half an hour. The connection is looked after here.
    pub const KEPT: Kept =
        Kept { conversation: Duration::from_mins(25), instructions: None, connection: Duration::ZERO };

    /// Gets ready to ask `model`. Nothing is sent yet. Must be called from asynchronous code.
    pub fn new(entry: Entry, model: &str, effort: &str, settings: &SessionSettings) -> Self {
        let tools: Vec<_> = own_tools().into_iter().chain(settings.tools.iter().cloned()).collect();
        let line = Line {
            address: format!("ws{}/responses", entry.api().trim_start_matches("http")),
            entry,
            base: json!({
                "type": "response.create",
                "model": model,
                "store": false,
                "reasoning": { "effort": effort },
                "prompt_cache_key": CACHE_KEY,
            }),
            preamble: preamble(&settings.instructions, &tools),
            connection: None,
            waiting: Vec::new(),
            watching: Vec::new(),
        };
        let (orders, incoming) = unbounded_channel();
        tokio::spawn(line.run(incoming));
        Self { orders }
    }

    /// Has the service read the instructions and the tools, so that the first reply does not
    /// wait for that, and finds out on the way whether requests are let in.
    pub async fn warm_up(&self) -> Result<(), Failure> {
        let (done, outcome) = oneshot::channel();
        self.order(Order::GetReady(Some(done)));
        outcome.await.unwrap_or_else(|_| Err(Failure::Passing("the connection was given up".to_owned())))
    }

    /// Makes sure that there is a connection, so that the next request does not wait for it.
    pub fn connect(&self) {
        self.order(Order::GetReady(None));
    }

    /// Sends a request. The reply is read in the background from now on.
    pub fn ask(&self, request: &Request) -> Reading {
        let (reader, events) = unbounded_channel();
        let previous = match &request.thread {
            Some(BetaMessageThreadParam::Continue(thread)) if !request.is_whole => {
                Some(thread.previous_message_id.clone())
            }
            _ => None,
        };
        self.order(Order::Answer(Question { input: items(&request.messages), previous, reader }));
        Reading::new(events, None)
    }

    fn order(&self, order: Order) {
        // The task ends only with the last copy of this, and then whoever waits is told by the
        // closed channel.
        let _ = self.orders.send(order);
    }
}

/// The task that owns the connection.
struct Line {
    entry: Entry,
    address: String,
    /// What every request says.
    base: Value,
    /// What a whole conversation begins with.
    preamble: Vec<Value>,
    connection: Option<Connection>,
    /// Whole conversations that wait until the instructions are read.
    waiting: Vec<Question>,
    /// Who wants to know when the instructions are read.
    watching: Vec<oneshot::Sender<Result<(), Failure>>>,
}

struct Connection {
    socket: Socket,
    opened_at: Instant,
    /// When the service was last heard. By the clock on the wall, which goes on while the Mac
    /// sleeps.
    heard_at: SystemTime,
    /// The next moment to look after the connection if nothing is heard until then.
    due: Instant,
    /// The service owes a sign of life by then.
    is_waiting: bool,
    instructions: Instructions,
    lanes: Vec<Lane>,
}

/// How far the service is with the instructions.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Instructions {
    /// It reads them.
    Reading,
    /// It has them, under this id.
    Read(String),
    /// It could not keep them, so they go with every whole conversation.
    Unkept,
}

/// A reply at a time is written on each lane.
#[derive(Debug, Default)]
struct Lane {
    writing: Option<Writing>,
    /// The id of the last response on it, which is what can be gone on from.
    last: Option<String>,
}

/// A reply being written.
#[derive(Debug)]
struct Writing {
    translator: Translator,
    reader: UnboundedSender<Event>,
    /// It goes on from the instructions and not from another reply.
    is_from_instructions: bool,
}

impl Line {
    async fn run(mut self, mut orders: UnboundedReceiver<Order>) {
        loop {
            tokio::select! {
                order = orders.recv() => match order {
                    Some(order) => self.carry_out(order).await,
                    None => return,
                },
                heard = next(self.connection.as_mut()) => self.take_in(heard).await,
            }
        }
    }

    async fn carry_out(&mut self, order: Order) {
        match order {
            Order::GetReady(watcher) => {
                self.watching.extend(watcher);
                if let Err(failure) = self.get_ready().await {
                    self.give_up(&failure);
                } else if self.connection.as_ref().is_some_and(Connection::has_instructions) {
                    self.report(&Ok(()));
                }
            }
            Order::Answer(question) if question.reader.is_closed() => {}
            Order::Answer(question) => {
                let reader = question.reader.clone();
                if let Err(failure) = self.answer(question).await {
                    self.give_up(&failure);
                    tell(&reader, Err(failure));
                }
            }
        }
    }

    /// Opens a connection unless there is one that can be relied on.
    async fn get_ready(&mut self) -> Result<(), Failure> {
        if let Some(connection) = &mut self.connection {
            let slept = connection.heard_at.elapsed().is_ok_and(|silence| silence > SLEPT);
            let is_old = connection.opened_at.elapsed() > OLD && !connection.is_writing();
            if !slept && !is_old {
                return connection.ping().await;
            }
            self.give_up(&Failure::NoConnection("the connection was no longer fresh".to_owned()));
        }
        let mut connection = Connection::new(self.dial().await?);
        let mut request = self.base.clone();
        request["stream_id"] = json!(INSTRUCTIONS_LANE);
        request["generate"] = json!(false);
        request["input"] = json!(self.preamble);
        connection.send(&request).await?;
        self.connection = Some(connection);
        Ok(())
    }

    async fn dial(&self) -> Result<Socket, Failure> {
        let token = token(&self.entry).await?;
        match open(&self.entry, &self.address, &token).await {
            Err(Failure::SignedOut) => {
                self.entry.distrust(&token);
                let token = self::token(&self.entry).await?;
                open(&self.entry, &self.address, &token).await
            }
            socket => socket,
        }
    }

    async fn answer(&mut self, question: Question) -> Result<(), Failure> {
        if let Some(previous) = &question.previous
            && !self.connection.as_ref().is_some_and(|connection| connection.remembers(previous))
        {
            tell(&question.reader, Err(Failure::ThreadLost));
            return Ok(());
        }
        if self.connection.is_none() {
            self.get_ready().await?;
        }
        let Some(connection) = &mut self.connection else { return Ok(()) };
        if question.previous.is_none() && connection.instructions == Instructions::Reading {
            self.waiting.push(question);
            return Ok(());
        }
        let mut request = self.base.clone();
        let Question { mut input, previous, reader } = question;
        let instructions = match &connection.instructions {
            Instructions::Read(id) if previous.is_none() => Some(id.clone()),
            _ => None,
        };
        let is_from_instructions = instructions.is_some();
        match previous.or(instructions) {
            Some(id) => request["previous_response_id"] = json!(id),
            None => input = self.preamble.iter().cloned().chain(input).collect(),
        }
        let Some(lane) = connection.free_lane(request["previous_response_id"].as_str()) else {
            tell(&reader, Err(Failure::Passing("too many replies are being written".to_owned())));
            return Ok(());
        };
        request["stream_id"] = json!(lane.to_string());
        request["input"] = json!(input);
        connection.lanes[lane].writing =
            Some(Writing { translator: Translator::default(), reader, is_from_instructions });
        connection.send(&request).await
    }

    /// Takes in what came over the connection.
    async fn take_in(&mut self, heard: Result<Option<Value>, Failure>) {
        let event = match heard {
            Ok(Some(event)) => event,
            Ok(None) => {
                if let Some(connection) = &mut self.connection
                    && let Err(failure) = connection.ping().await
                {
                    self.give_up(&failure);
                }
                return;
            }
            Err(failure) => return self.give_up(&failure),
        };
        match event["stream_id"].as_str() {
            Some(INSTRUCTIONS_LANE) => self.instructions_event(&event).await,
            Some(lane) => {
                if let (Some(connection), Ok(lane)) = (&mut self.connection, lane.parse()) {
                    connection.reply_event(lane, &event);
                }
            }
            None if event["type"] == "error" => self.give_up(&failure(&event["error"])),
            None => {}
        }
    }

    async fn instructions_event(&mut self, event: &Value) {
        let Some(connection) = &mut self.connection else { return };
        let outcome = match event["type"].as_str().unwrap_or_default() {
            "response.completed" => {
                let id = event["response"]["id"].as_str().unwrap_or_default().to_owned();
                connection.instructions = Instructions::Read(id);
                Ok(())
            }
            "response.failed" => Err(failure(&event["response"]["error"])),
            "error" => Err(failure(&event["error"])),
            _ => return,
        };
        if let Err(failure) = &outcome {
            tracing::warn!(%failure, "the instructions could not be read ahead of time");
            connection.instructions = Instructions::Unkept;
        }
        self.report(&outcome);
        for question in std::mem::take(&mut self.waiting) {
            let reader = question.reader.clone();
            if let Err(failure) = self.answer(question).await {
                self.give_up(&failure);
                tell(&reader, Err(failure));
            }
        }
    }

    /// Tells those who wait for the instructions to be read what came of it.
    fn report(&mut self, outcome: &Result<(), Failure>) {
        for watcher in self.watching.drain(..) {
            // Whoever no longer waits needs no answer.
            let _ = watcher.send(outcome.clone());
        }
    }

    /// Leaves the connection behind and tells all who waited for something on it.
    fn give_up(&mut self, failure: &Failure) {
        tracing::debug!(%failure, "the connection to OpenAI is given up");
        self.report(&Err(failure.clone()));
        let written = self.connection.take().into_iter().flat_map(|connection| connection.lanes);
        let readers = written.filter_map(|lane| lane.writing).map(|writing| writing.reader);
        for reader in readers.chain(self.waiting.drain(..).map(|question| question.reader)) {
            tell(&reader, Err(failure.clone()));
        }
    }
}

impl Connection {
    fn new(socket: Socket) -> Self {
        Self {
            socket,
            opened_at: Instant::now(),
            heard_at: SystemTime::now(),
            due: Instant::now() + PING_EVERY,
            is_waiting: false,
            instructions: Instructions::Reading,
            lanes: Vec::new(),
        }
    }

    fn has_instructions(&self) -> bool {
        self.instructions != Instructions::Reading
    }

    fn is_writing(&self) -> bool {
        self.lanes.iter().any(|lane| lane.writing.is_some())
    }

    /// True when the response `id` can be gone on from.
    fn remembers(&self, id: &str) -> bool {
        self.lanes.iter().any(|lane| lane.last.as_deref() == Some(id))
    }

    /// The number of a lane nothing is written on. It is not the one of the response `previous`,
    /// which would be forgotten with the next one there although this one may be taken back.
    fn free_lane(&mut self, previous: Option<&str>) -> Option<usize> {
        let is_free =
            |lane: &Lane| lane.writing.is_none() && (lane.last.is_none() || lane.last.as_deref() != previous);
        let free = self.lanes.iter().position(is_free);
        if free.is_none() && self.lanes.len() < MOST_LANES {
            self.lanes.push(Lane::default());
            return Some(self.lanes.len() - 1);
        }
        free
    }

    /// Asks for a sign of life.
    async fn ping(&mut self) -> Result<(), Failure> {
        self.put(Message::Ping(Vec::new().into())).await
    }

    async fn send(&mut self, request: &Value) -> Result<(), Failure> {
        self.put(Message::text(request.to_string())).await
    }

    async fn put(&mut self, message: Message) -> Result<(), Failure> {
        let patience = SILENCE_TIMEOUT + Duration::from_millis((message.len() / SLOWEST_UPLOAD) as u64);
        // What is owed already is not put off by what is sent after it.
        if !std::mem::replace(&mut self.is_waiting, true) {
            self.due = Instant::now() + patience;
        }
        match timeout(patience, self.socket.send(message)).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(broken(&error)),
            Err(_) => Err(Failure::NoConnection("the service takes nothing in".to_owned())),
        }
    }

    /// The next event, or `None` when it is time for a ping.
    async fn next(&mut self) -> Result<Option<Value>, Failure> {
        loop {
            let message = match timeout_at(self.due, self.socket.next()).await {
                Ok(Some(Ok(message))) => message,
                Ok(Some(Err(error))) => return Err(broken(&error)),
                Ok(None) => {
                    return Err(Failure::NoConnection("the service closed the connection".to_owned()));
                }
                Err(_) if self.is_waiting => {
                    return Err(Failure::NoConnection("the service has fallen silent".to_owned()));
                }
                Err(_) => return Ok(None),
            };
            self.heard_at = SystemTime::now();
            self.is_waiting = false;
            self.due = Instant::now() + PING_EVERY;
            if let Message::Text(text) = message {
                let event = serde_json::from_str(text.as_str());
                return event.map(Some).map_err(|_| Failure::Passing("an event cannot be read".to_owned()));
            }
        }
    }

    /// Takes in an event of the reply on `lane`.
    fn reply_event(&mut self, lane: usize, event: &Value) {
        let Some(lane) = self.lanes.get_mut(lane) else { return };
        let Some(writing) = &mut lane.writing else { return };
        let told = writing.translator.read(event);
        let is_over = match event["type"].as_str().unwrap_or_default() {
            "response.completed" | "response.incomplete" => {
                lane.last = event["response"]["id"].as_str().map(str::to_owned);
                true
            }
            "response.failed" | "error" => true,
            _ => told.is_err(),
        };
        if told == Err(Failure::ThreadLost) && writing.is_from_instructions {
            self.instructions = Instructions::Unkept;
        }
        match told {
            Ok(events) => events.into_iter().for_each(|event| tell(&writing.reader, Ok(event))),
            Err(failure) => tell(&writing.reader, Err(failure)),
        }
        if is_over {
            lane.writing = None;
        }
    }
}

/// What comes over the connection next, or never when there is none.
async fn next(connection: Option<&mut Connection>) -> Result<Option<Value>, Failure> {
    match connection {
        Some(connection) => connection.next().await,
        None => std::future::pending().await,
    }
}

/// Hands something to whoever reads the reply, unless they hung up.
fn tell(reader: &UnboundedSender<Event>, event: Event) {
    let _ = reader.send(event);
}

/// A token that lets requests in.
async fn token(entry: &Entry) -> Result<ApiKey, Failure> {
    let entry = entry.clone();
    let token = tokio::task::spawn_blocking(move || entry.token()).await;
    token.map_err(|error| Failure::Passing(error.to_string()))?.map_err(|error| match error {
        AccountError::SignedOut => Failure::SignedOut,
        AccountError::Unreachable(reason) => Failure::NoConnection(reason),
        AccountError::Refused(reason) => Failure::PlanRefused(reason),
    })
}

/// Opens a connection with the `token` of `entry`. [`Failure::SignedOut`] means that the one of a
/// plan is not accepted.
async fn open(entry: &Entry, address: &str, token: &ApiKey) -> Result<Socket, Failure> {
    let mut request =
        address.into_client_request().map_err(|error| Failure::Other(format!("no address: {error}")))?;
    let mut bearer = HeaderValue::from_str(&format!("Bearer {}", token.expose()))
        .map_err(|_| refusal(entry, UNAUTHORIZED, None))?;
    bearer.set_sensitive(true);
    request.headers_mut().insert(AUTHORIZATION, bearer);
    // TLS needs one process-wide crypto provider. Installing it twice is harmless.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    match timeout(CONNECT_TIMEOUT, connect_async_with_config(request, None, true)).await {
        Ok(Ok((socket, _))) => Ok(socket),
        Ok(Err(WsError::Http(answer))) => {
            Err(refusal(entry, answer.status().as_u16(), answer.body().as_deref()))
        }
        Ok(Err(error)) => Err(broken(&error)),
        Err(_) => Err(Failure::NoConnection("it took too long".to_owned())),
    }
}

/// Why the service did not open a connection for `entry`.
fn refusal(entry: &Entry, status: u16, body: Option<&[u8]>) -> Failure {
    let body: Value = body.and_then(|body| serde_json::from_slice(body).ok()).unwrap_or_default();
    match (entry, status, failure(&body["error"])) {
        (_, _, known @ (Failure::PlanUsedUp | Failure::PlanRefused(_) | Failure::OutOfCredit)) => known,
        (Entry::Plan(_), UNAUTHORIZED, _) => Failure::SignedOut,
        (Entry::Key(..), UNAUTHORIZED, _) => Failure::InvalidKey,
        (Entry::Plan(_), 403, _) => {
            let detail = body["detail"].as_str().unwrap_or("it was not allowed");
            Failure::PlanRefused(detail.chars().take(300).collect())
        }
        (Entry::Key(..), 403, _) => {
            let reason = body["error"]["message"].as_str().unwrap_or("the service does not allow it");
            Failure::Other(reason.chars().take(300).collect())
        }
        // The body is only there if it came along with the head, and this is what the status is for.
        (Entry::Plan(_), 429, _) if body["error"].is_null() => Failure::PlanUsedUp,
        _ => Failure::Passing(format!("the service answered {status}")),
    }
}

fn broken(error: &WsError) -> Failure {
    Failure::NoConnection(match error {
        WsError::Io(error) => error.kind().to_string(),
        WsError::ConnectionClosed | WsError::AlreadyClosed => "the connection was closed".to_owned(),
        _ => "the connection broke".to_owned(),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{Entry, INSTRUCTIONS_LANE, Service, refusal};
    use crate::chatgpt::account::tests::signed_in;
    use crate::chatgpt::pretended;
    use crate::chatgpt::site::Site;
    use crate::local::{Failure, Reading, Request};
    use crate::protocol::SessionSettings;
    use crate::realtime::ApiKey;
    use anthropic::types::beta::messages::{
        BetaContentBlockDelta, BetaMessageParam, BetaMessageStreamEvent, BetaMessageThreadParam,
    };
    use futures_util::{SinkExt as _, StreamExt as _};
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex, PoisonError};
    use tokio::net::{TcpListener, TcpStream};
    use tokio_tungstenite::accept_hdr_async;
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request as Handshake, Response};

    /// What the pretended service does about a request.
    pub enum Answer {
        /// It writes this.
        Text(&'static str),
        /// It writes this and never comes to an end.
        Endless(&'static str),
        /// It fails with this code.
        Error(&'static str),
        /// It says nothing, and nothing after that.
        Nothing,
        /// It hangs up.
        HangUp,
    }

    type Asked = Arc<Mutex<Vec<Value>>>;

    /// A service that lets in whoever has a token in `tokens` and treats each request as `answer`
    /// says. Returns where it is and the requests it gets, the connections among them.
    pub async fn pretend(
        tokens: &'static [&'static str],
        answer: impl Fn(usize, &Value) -> Answer + Send + Sync + 'static,
    ) -> (Site, Asked) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let address = format!("http://{}", listener.local_addr().expect("an address"));
        let (asked, answer) = (Asked::default(), Arc::new(answer));
        let log = Arc::clone(&asked);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(stream, tokens, Arc::clone(&log), Arc::clone(&answer)));
            }
        });
        (Site::new(&address, &format!("{address}/v1")), asked)
    }

    async fn serve(
        stream: TcpStream,
        tokens: &[&str],
        asked: Asked,
        answer: Arc<impl Fn(usize, &Value) -> Answer>,
    ) {
        let let_in = |request: &Handshake, response: Response| -> Result<Response, ErrorResponse> {
            assert_eq!(request.uri().path(), "/v1/responses");
            let token = request.headers()["authorization"].to_str().unwrap_or_default();
            if tokens.iter().any(|known| token == format!("Bearer {known}")) {
                return Ok(response);
            }
            let mut refusal = ErrorResponse::new(None);
            *refusal.status_mut() = tokio_tungstenite::tungstenite::http::StatusCode::UNAUTHORIZED;
            Err(refusal)
        };
        let Ok(mut socket) = accept_hdr_async(stream, let_in).await else { return };
        while let Some(Ok(message)) = socket.next().await {
            let Message::Text(text) = message else { continue };
            let request: Value = serde_json::from_str(text.as_str()).expect("json");
            let count = {
                let mut asked = held(&asked);
                asked.push(request.clone());
                asked.len()
            };
            let id = format!("resp_{count}");
            let events = match answer(count, &request) {
                Answer::HangUp => return,
                Answer::Nothing => return std::future::pending().await,
                Answer::Error(code) => {
                    vec![json!({ "type": "error", "error": { "code": code, "message": code } })]
                }
                Answer::Text(text) => {
                    let end = json!({ "type": "response.completed", "response": { "id": id } });
                    beginning(&id, text).into_iter().chain([end]).collect()
                }
                Answer::Endless(text) => beginning(&id, text),
            };
            for mut event in events {
                event["stream_id"] = request["stream_id"].clone();
                socket.send(Message::text(event.to_string())).await.expect("a client");
            }
        }
    }

    fn beginning(id: &str, text: &str) -> Vec<Value> {
        vec![
            json!({ "type": "response.created", "response": { "id": id, "model": "gpt" } }),
            json!({ "type": "response.output_text.delta", "output_index": 0, "content_index": 0, "delta": text }),
        ]
    }

    fn held<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn service(site: Site) -> Service {
        service_through(Entry::Plan(signed_in(site, 3600).0))
    }

    fn service_through(entry: Entry) -> Service {
        let settings = SessionSettings {
            instructions: "Help the person.".to_owned(),
            voice: "F1".to_owned(),
            is_text_only: false,
            tools: Vec::new(),
        };
        Service::new(entry, "gpt-6-luna", "low", &settings)
    }

    fn whole(text: &str) -> Request {
        let thread = Some(BetaMessageThreadParam::create());
        Request { messages: vec![BetaMessageParam::user(text)], thread, is_whole: true }
    }

    fn going_on_from(id: &str, text: &str) -> Request {
        let thread = Some(BetaMessageThreadParam::continue_from(id));
        Request { messages: vec![BetaMessageParam::user(text)], thread, is_whole: false }
    }

    /// Reads a reply to its end. Returns its id and its text.
    async fn read(mut reading: Reading) -> Result<(String, String), Failure> {
        let (mut id, mut text) = (String::new(), String::new());
        while let Some(event) = reading.next().await {
            match event? {
                BetaMessageStreamEvent::MessageStart(start) => id = start.message.id,
                BetaMessageStreamEvent::ContentBlockDelta(delta) => {
                    if let BetaContentBlockDelta::Text(delta) = delta.delta {
                        text.push_str(&delta.text);
                    }
                }
                BetaMessageStreamEvent::MessageStop(_) => return Ok((id, text)),
                _ => {}
            }
        }
        Err(Failure::Other("the reply has no end".to_owned()))
    }

    #[tokio::test]
    async fn conversations_begin_from_the_instructions_and_go_on_from_the_last_reply() {
        let (site, asked) = pretend(&["token_1"], |_, _| Answer::Text("Привіт!")).await;
        let service = service(site);
        service.warm_up().await.expect("the plan may be used");
        let (first, text) = read(service.ask(&whole("Привіт"))).await.expect("a reply");
        assert_eq!(text, "Привіт!");
        let (second, _) = read(service.ask(&going_on_from(&first, "Як справи?"))).await.expect("a reply");
        read(service.ask(&going_on_from(&second, "Бувай"))).await.expect("a reply");
        read(service.ask(&whole("Привіт знову"))).await.expect("a reply");

        let asked = held(&asked).clone();
        assert_eq!(asked.len(), 5);
        assert_eq!(
            (&asked[0]["generate"], &asked[0]["stream_id"]),
            (&json!(false), &json!(INSTRUCTIONS_LANE))
        );
        assert_eq!(asked[0]["input"][0]["content"][0]["text"], "Help the person.");
        assert_eq!(asked[0]["input"][1]["tools"][0]["name"], "act");
        for (index, previous) in [(1, "resp_1"), (2, "resp_2"), (3, "resp_3"), (4, "resp_1")] {
            assert_eq!(asked[index]["previous_response_id"], previous);
            assert_eq!(asked[index]["input"].as_array().map(Vec::len), Some(1), "only what is new");
            assert_ne!(asked[index]["stream_id"], INSTRUCTIONS_LANE);
        }
        assert_ne!(asked[1]["stream_id"], asked[2]["stream_id"], "what is gone on from stays");
        assert_eq!(asked[1]["stream_id"], asked[3]["stream_id"], "lanes are used again");
        for request in &asked {
            assert_eq!((&request["type"], &request["store"]), (&json!("response.create"), &json!(false)));
            assert_eq!(request["reasoning"], json!({ "effort": "low" }));
            assert!(request.get("stream").is_none());
        }
    }

    #[tokio::test]
    async fn a_reply_nobody_waits_for_does_not_hold_up_the_next_one() {
        let (site, asked) = pretend(&["token_1"], |count, _| match count {
            3 => Answer::Endless("Відкриваю"),
            _ => Answer::Text("Так."),
        })
        .await;
        let service = service(site);
        let (first, _) = read(service.ask(&whole("Привіт"))).await.expect("a reply");
        let mut endless = service.ask(&going_on_from(&first, "Відкрий"));
        assert!(matches!(endless.next().await, Some(Ok(_))), "it is being written");
        drop(endless);
        let (_, text) = read(service.ask(&going_on_from(&first, "Відкрий пошту"))).await.expect("a reply");
        assert_eq!(text, "Так.");
        let asked = held(&asked);
        assert_eq!(asked[2]["previous_response_id"], asked[3]["previous_response_id"]);
        assert_ne!(asked[2]["stream_id"], asked[3]["stream_id"]);
    }

    #[tokio::test]
    async fn a_reply_the_connection_does_not_remember_is_not_gone_on_from() {
        let (site, asked) = pretend(&["token_1"], |count, _| match count {
            2 => Answer::HangUp,
            _ => Answer::Text("Так."),
        })
        .await;
        let service = service(site);
        service.warm_up().await.expect("the plan may be used");
        assert_eq!(read(service.ask(&going_on_from("resp_9", "І?"))).await, Err(Failure::ThreadLost));
        assert_eq!(held(&asked).len(), 1, "that is known without asking");
        let broken = read(service.ask(&whole("Привіт"))).await;
        assert!(matches!(broken, Err(Failure::NoConnection(_))), "{broken:?}");
        let (_, text) = read(service.ask(&whole("Привіт"))).await.expect("a new connection");
        assert_eq!(text, "Так.");
    }

    #[tokio::test]
    async fn instructions_that_are_not_kept_go_with_the_conversation() {
        let (site, asked) = pretend(&["token_1"], |count, _| match count {
            1 => Answer::Error("server_error"),
            _ => Answer::Text("Так."),
        })
        .await;
        let service = service(site);
        read(service.ask(&whole("Привіт"))).await.expect("a reply");
        let last = held(&asked).last().cloned().expect("a request");
        assert!(last.get("previous_response_id").is_none());
        assert_eq!(last["input"].as_array().map(Vec::len), Some(3));
        assert_eq!(last["input"][0]["role"], "developer");
    }

    #[tokio::test]
    async fn a_token_that_is_not_accepted_is_replaced_once() {
        let renewed = json!({ "access_token": "token_2", "refresh_token": "refresh_2", "expires_in": 3600 });
        let tokens = pretended::Service::start(move |_| (200, renewed.clone()));
        let (models, _) = pretend(&["token_2"], |_, _| Answer::Text("Так.")).await;
        let site = Site::new(&tokens.site().sign_in, &models.api);
        assert_eq!(service(site).warm_up().await, Ok(()));
        let (closed, _) = pretend(&[], |_, _| Answer::Nothing).await;
        let site = Site::new(&tokens.site().sign_in, &closed.api);
        assert_eq!(service(site).warm_up().await, Err(Failure::SignedOut));
        assert_eq!(tokens.asked().len(), 2);
    }

    #[tokio::test]
    async fn an_api_key_lets_requests_in_as_it_is() {
        let (site, asked) = pretend(&["sk-test"], |_, _| Answer::Text("Так.")).await;
        let service = service_through(Entry::Key(ApiKey::new("sk-test"), site));
        service.warm_up().await.expect("the key is accepted");
        let (_, text) = read(service.ask(&whole("Привіт"))).await.expect("a reply");
        assert_eq!(text, "Так.");
        assert_eq!(held(&asked)[1]["model"], "gpt-6-luna");
    }

    #[tokio::test]
    async fn an_api_key_that_is_not_accepted_is_told_at_once() {
        for key in ["sk-revoked", "sk-é"] {
            let (site, asked) = pretend(&["sk-test"], |_, _| Answer::Text("Так.")).await;
            let service = service_through(Entry::Key(ApiKey::new(key), site));
            assert_eq!(service.warm_up().await, Err(Failure::InvalidKey), "{key}");
            assert!(held(&asked).is_empty(), "{key}");
        }
    }

    #[tokio::test]
    async fn an_account_without_credit_is_told_at_once() {
        let (site, _) = pretend(&["sk-test"], |_, _| Answer::Error("credit_balance_exhausted")).await;
        let service = service_through(Entry::Key(ApiKey::new("sk-test"), site));
        assert_eq!(service.warm_up().await, Err(Failure::OutOfCredit));
        assert_eq!(read(service.ask(&whole("Привіт"))).await, Err(Failure::OutOfCredit));
    }

    #[tokio::test]
    async fn a_plan_that_is_used_up_is_told_at_once() {
        let used_up = "subscription_sharing_usage_limit_exceeded";
        let (site, _) = pretend(&["token_1"], move |_, _| Answer::Error(used_up)).await;
        let service = service(site);
        assert_eq!(service.warm_up().await, Err(Failure::PlanUsedUp));
        assert_eq!(read(service.ask(&whole("Привіт"))).await, Err(Failure::PlanUsedUp));
    }

    #[tokio::test]
    async fn a_connection_that_has_fallen_silent_is_given_up() {
        let (site, _) = pretend(&["token_1"], |count, _| match count {
            1 => Answer::Text(""),
            _ => Answer::Nothing,
        })
        .await;
        let service = service(site);
        service.warm_up().await.expect("the plan may be used");
        let silence = read(service.ask(&whole("Привіт"))).await;
        assert!(matches!(silence, Err(Failure::NoConnection(_))), "{silence:?}");
    }

    #[test]
    fn a_refused_connection_says_why() {
        let plan = Entry::Plan(signed_in(Site::default(), 3600).0);
        assert_eq!(refusal(&plan, 401, None), Failure::SignedOut);
        assert_eq!(refusal(&plan, 429, None), Failure::PlanUsedUp);
        let detail = Some(&br#"{"detail":"not in this country"}"#[..]);
        assert_eq!(refusal(&plan, 403, detail), Failure::PlanRefused("not in this country".to_owned()));
        let code = Some(&br#"{"error":{"code":"subscription_sharing_usage_limit_exceeded"}}"#[..]);
        assert_eq!(refusal(&plan, 429, code), Failure::PlanUsedUp);
        assert_eq!(refusal(&plan, 503, None), Failure::Passing("the service answered 503".to_owned()));
    }

    #[test]
    fn a_connection_refused_to_an_api_key_never_speaks_of_a_plan() {
        let key = Entry::Key(ApiKey::new("sk-test"), Site::default());
        let wrong = Some(&br#"{"error":{"code":"invalid_api_key","message":"Incorrect API key"}}"#[..]);
        assert_eq!(refusal(&key, 401, wrong), Failure::InvalidKey);
        assert_eq!(refusal(&key, 401, None), Failure::InvalidKey);
        let country = Some(&br#"{"error":{"message":"Country not supported"}}"#[..]);
        assert_eq!(refusal(&key, 403, country), Failure::Other("Country not supported".to_owned()));
        assert_eq!(refusal(&key, 403, None), Failure::Other("the service does not allow it".to_owned()));
        let empty = Some(&br#"{"error":{"code":"credit_balance_exhausted"}}"#[..]);
        assert_eq!(refusal(&key, 429, empty), Failure::OutOfCredit);
        for body in [None, Some(&br#"{"error":{"code":"rate_limit_exceeded"}}"#[..])] {
            let busy = refusal(&key, 429, body);
            assert_eq!(busy, Failure::Passing("the service answered 429".to_owned()));
        }
    }
}
