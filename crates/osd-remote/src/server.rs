//! The web server of the page. Only this Mac can reach it; a tunnel passes it on.

use crate::hub::News;
use crate::screen::{View, pieces};
use crate::{AccessKey, Desk, Hub, PORT};
use axum::body::{Body, Bytes};
use axum::extract::{Query, Request, State};
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use osd_capture::{Pixels, Region};
use osd_command::{Command, KeyChord, MAIN_DISPLAY, MAX_DISPLAYS, MouseButton, Point};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::{Ipv4Addr, TcpListener};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;
use tokio::sync::{broadcast, oneshot};
use tokio::time::Instant;

/// The files of the page: address, kind, contents.
const FILES: [(&str, &str, &[u8]); 13] = [
    ("/", "text/html; charset=utf-8", include_bytes!("../web/index.html")),
    ("/remote.css", "text/css; charset=utf-8", include_bytes!("../web/remote.css")),
    ("/main.js", SCRIPT, include_bytes!("../web/main.js")),
    ("/connection.js", SCRIPT, include_bytes!("../web/connection.js")),
    ("/flight.js", SCRIPT, include_bytes!("../web/flight.js")),
    ("/gestures.js", SCRIPT, include_bytes!("../web/gestures.js")),
    ("/screen.js", SCRIPT, include_bytes!("../web/screen.js")),
    ("/talk.js", SCRIPT, include_bytes!("../web/talk.js")),
    ("/view.js", SCRIPT, include_bytes!("../web/view.js")),
    ("/words.js", SCRIPT, include_bytes!("../web/words.js")),
    ("/icon.png", "image/png", include_bytes!("../web/icon.png")),
    ("/fixel-regular.woff2", FONT, include_bytes!("../web/third_party/fixel/FixelText-Regular.woff2")),
    ("/fixel-semibold.woff2", FONT, include_bytes!("../web/third_party/fixel/FixelText-SemiBold.woff2")),
];
const SCRIPT: &str = "text/javascript; charset=utf-8";
const FONT: &str = "font/woff2";

/// What the page may do in the browser: use its own files and talk to this server.
const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'; \
    img-src 'self' blob:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// How long a page waits for the screen to change before it is told that nothing did.
const LONGEST_WAIT: Duration = Duration::from_secs(20);
/// The pause between two looks at a screen that does not change.
const LOOK_PAUSE: Duration = Duration::from_millis(80);
/// How often a page with no news is told that the connection stands.
const PING_EVERY: Duration = Duration::from_secs(10);
/// How many pages are remembered with the picture they show.
const MOST_PAGES: usize = 4;
/// The widths of a picture that may be asked for.
const WIDTHS: std::ops::RangeInclusive<u32> = 160..=2560;
/// The longest text that is taken, in characters.
const LONGEST_TEXT: usize = 10_000;
/// The most points in a drag, each of which takes a moment.
const LONGEST_DRAG: usize = 16;
/// The furthest one gesture scrolls, in pixels.
const FURTHEST_SCROLL: i32 = 10_000;

/// A request that is turned down, with the reason for the person.
type Refusal = (StatusCode, String);

/// The running server. It ends when this is dropped.
pub struct Server {
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// Starts it on [`PORT`]. Whoever has `key` can see and control what `desk` offers.
    ///
    /// # Errors
    /// Returns an error when the port is taken.
    pub fn start(desk: Arc<dyn Desk>, hub: Arc<Hub>, key: AccessKey) -> std::io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, PORT)).map_err(|error| {
            if error.kind() != std::io::ErrorKind::AddrInUse {
                return error;
            }
            let taken = format!("Port {PORT} is taken by another app, perhaps by another OpenSkyDrive.");
            std::io::Error::new(error.kind(), taken)
        })?;
        Self::on(listener, desk, hub, key)
    }

    fn on(
        listener: TcpListener,
        desk: Arc<dyn Desk>,
        hub: Arc<Hub>,
        key: AccessKey,
    ) -> std::io::Result<Self> {
        listener.set_nonblocking(true)?;
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        let (stop, stopped) = oneshot::channel();
        let thread = std::thread::Builder::new().name("remote".to_owned()).spawn(move || {
            let ended = runtime.block_on(async {
                let listener = tokio::net::TcpListener::from_std(listener)?;
                tokio::select! {
                    ended = axum::serve(listener, router(desk, hub, key)) => ended,
                    _ = stopped => Ok(()),
                }
            });
            if let Err(error) = ended {
                tracing::error!(%error, "the page for the phone is no longer served");
            }
            // Pages hold their connections open: nothing here waits for them.
            runtime.shutdown_background();
        })?;
        Ok(Self { stop: Some(stop), thread: Some(thread) })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // The thread is gone already if serving failed.
        let _ = self.stop.take().map(|stop| stop.send(()));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The link that opens the page at `address`. The key stands behind the `#`, which browsers
/// keep to themselves.
pub fn link(address: &str, key: &AccessKey) -> String {
    format!("{address}/#{}", key.as_str())
}

/// What the requests share.
struct App {
    desk: Arc<dyn Desk>,
    hub: Arc<Hub>,
    key: AccessKey,
    /// The picture each page shows, by the number the page gave itself.
    shown: Mutex<BTreeMap<u32, Arc<Shown>>>,
    /// Counts the pictures.
    pictures: AtomicU64,
    /// How many pages are connected.
    pages: AtomicUsize,
}

/// A picture that a page got.
struct Shown {
    number: u64,
    view: View,
    pixels: Pixels,
}

impl App {
    fn shown(&self) -> MutexGuard<'_, BTreeMap<u32, Arc<Shown>>> {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps what `page` now shows and gives its number.
    fn keep(&self, page: u32, view: View, pixels: Pixels) -> u64 {
        let number = self.pictures.fetch_add(1, Ordering::Relaxed) + 1;
        let mut shown = self.shown();
        shown.insert(page, Arc::new(Shown { number, view, pixels }));
        if shown.len() > MOST_PAGES {
            let oldest = shown.iter().min_by_key(|(_, shown)| shown.number).map(|(page, _)| *page);
            oldest.and_then(|page| shown.remove(&page));
        }
        number
    }
}

fn router(desk: Arc<dyn Desk>, hub: Arc<Hub>, key: AccessKey) -> Router {
    let app = Arc::new(App {
        desk,
        hub,
        key,
        shown: Mutex::default(),
        pictures: AtomicU64::new(0),
        pages: AtomicUsize::new(0),
    });
    let private = Router::new()
        .route("/api/news", get(news))
        .route("/api/screen", get(screen))
        .route("/api/ask", post(ask))
        .route("/api/stop", post(stop))
        .route("/api/act", post(act))
        .layer(middleware::from_fn_with_state(Arc::clone(&app), only_with_key))
        .with_state(app);
    let page = FILES.into_iter().fold(Router::new(), |router, (address, kind, contents)| {
        router.route(address, get(move || async move { ([(header::CONTENT_TYPE, kind)], contents) }))
    });
    page.merge(private).layer(middleware::map_response(with_policy))
}

/// Tells the browser what the page may do, and to ask again for its files: the app may have been
/// updated since.
async fn with_policy(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(POLICY));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn only_with_key(State(app): State<Arc<App>>, request: Request, next: Next) -> Response {
    let given = request.headers().get(header::AUTHORIZATION).and_then(|value| value.to_str().ok());
    let given = given.and_then(|value| value.strip_prefix("Bearer "));
    if given.is_some_and(|given| app.key.is(given)) {
        next.run(request).await
    } else {
        StatusCode::UNAUTHORIZED.into_response()
    }
}

/// A page's connection: while there is one, the Mac is watched.
struct Watching(Arc<App>);

impl Watching {
    fn begin(app: Arc<App>) -> Self {
        if app.pages.fetch_add(1, Ordering::SeqCst) == 0 {
            app.desk.on_watched(true);
        }
        Self(app)
    }
}

impl Drop for Watching {
    fn drop(&mut self) {
        if self.0.pages.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.0.desk.on_watched(false);
        }
    }
}

/// Tells the page what goes on, one line of JSON at a time, for as long as it listens.
async fn news(State(app): State<Arc<App>>) -> Response {
    let (hello, more) = app.hub.listen();
    let start = (Some(hello), more, Watching::begin(Arc::clone(&app)));
    let lines = futures_util::stream::unfold(start, |(hello, mut more, watching)| async move {
        let news = match hello {
            Some(hello) => hello,
            None => match tokio::time::timeout(PING_EVERY, more.recv()).await {
                Err(_) => News::Ping,
                Ok(Ok(news)) => news,
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => {
                    let (hello, afresh) = watching.0.hub.listen();
                    more = afresh;
                    hello
                }
                Ok(Err(broadcast::error::RecvError::Closed)) => return None,
            },
        };
        let mut line = serde_json::to_vec(&news).ok()?;
        line.push(b'\n');
        Some((Ok::<_, Infallible>(Bytes::from(line)), (None, more, watching)))
    });
    ([(header::CONTENT_TYPE, "application/x-ndjson")], Body::from_stream(lines)).into_response()
}

/// What a page wants to see.
#[derive(Debug, Deserialize)]
struct Wanted {
    /// The number the page gave itself.
    page: u32,
    /// The number of the picture it shows.
    have: Option<u64>,
    display: u32,
    /// `left,top,right,bottom` in the picture of the display.
    region: Option<String>,
    width: u32,
}

impl Wanted {
    fn view(&self) -> Option<View> {
        let is_display = (MAIN_DISPLAY..=MAX_DISPLAYS).contains(&self.display);
        let region = match &self.region {
            Some(region) => Some(parse_region(region)?),
            None => None,
        };
        (is_display && WIDTHS.contains(&self.width)).then_some(View {
            display: self.display,
            region,
            width: self.width,
        })
    }
}

fn parse_region(text: &str) -> Option<Region> {
    let edges: Vec<f64> = text.split(',').map(|edge| edge.parse().ok()).collect::<Option<_>>()?;
    let [left, top, right, bottom] = edges[..] else {
        return None;
    };
    let is_area = left >= 0.0 && top >= 0.0 && right >= left + 1.0 && bottom >= top + 1.0;
    (is_area && right.is_finite() && bottom.is_finite()).then_some(Region { left, top, right, bottom })
}

/// Gives the page what changed in its view, as soon as something did.
async fn screen(State(app): State<Arc<App>>, Query(wanted): Query<Wanted>) -> Result<Response, Refusal> {
    let view = wanted.view().ok_or((StatusCode::BAD_REQUEST, "There is no such view.".to_owned()))?;
    let before = app.shown().get(&wanted.page).cloned();
    let before = before.filter(|shown| wanted.have == Some(shown.number) && shown.view == view);
    let until = Instant::now() + LONGEST_WAIT;
    loop {
        let (desk, before) = (Arc::clone(&app.desk), before.clone());
        let look = move || {
            let pixels = desk.look(&view)?;
            let changes = pieces(before.as_ref().map(|shown| &shown.pixels), &pixels);
            Ok((pixels, changes.map_err(|error| error.to_string())?))
        };
        let (pixels, changes) = off_this_thread(look).await?;
        if !changes.is_empty() {
            let size = format!("{}x{}", pixels.layout.width, pixels.layout.height);
            let number = app.keep(wanted.page, view, pixels);
            let headers = [
                (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
                (HeaderName::from_static("x-picture"), number.to_string()),
                (HeaderName::from_static("x-size"), size),
            ];
            return Ok((headers, changes).into_response());
        }
        if Instant::now() >= until {
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
        tokio::time::sleep(LOOK_PAUSE).await;
    }
}

/// What the person wrote to the assistant.
#[derive(Debug, Deserialize)]
struct Message {
    text: String,
}

async fn ask(State(app): State<Arc<App>>, Json(message): Json<Message>) -> Result<StatusCode, Refusal> {
    let text = message.text.trim().to_owned();
    if text.is_empty() || text.chars().count() > LONGEST_TEXT {
        return Err((StatusCode::BAD_REQUEST, "The message is empty or too long.".to_owned()));
    }
    app.desk.ask(text);
    Ok(StatusCode::NO_CONTENT)
}

async fn stop(State(app): State<Arc<App>>) -> StatusCode {
    app.desk.stop();
    StatusCode::NO_CONTENT
}

/// What the person does on the Mac themselves.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Act {
    Click {
        at: Spot,
        #[serde(default)]
        button: Button,
        count: u8,
    },
    Drag {
        path: Vec<Spot>,
    },
    Scroll {
        at: Spot,
        dx: i32,
        dy: i32,
    },
    Press {
        keys: String,
    },
    Type {
        text: String,
    },
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Button {
    #[default]
    Left,
    Right,
}

/// A place in the picture of a display.
#[derive(Debug, Clone, Copy, Deserialize)]
struct Spot {
    display: u32,
    x: f64,
    y: f64,
}

impl Spot {
    fn point(self) -> Option<Point> {
        let is_display = (MAIN_DISPLAY..=MAX_DISPLAYS).contains(&self.display);
        is_display.then(|| Point::on_display(self.display, self.x, self.y))
    }
}

impl Act {
    /// The command for it, or `None` when it makes no sense.
    fn command(self) -> Option<Command> {
        match self {
            Self::Click { at, button, count: count @ 1..=3 } => {
                let button = match button {
                    Button::Left => MouseButton::Left,
                    Button::Right => MouseButton::Right,
                };
                Some(Command::Click { button, count, at: Some(at.point()?) })
            }
            Self::Drag { path } if (2..=LONGEST_DRAG).contains(&path.len()) => {
                let path = path.into_iter().map(Spot::point).collect::<Option<_>>()?;
                Some(Command::Drag { button: MouseButton::Left, path })
            }
            Self::Scroll { at, dx, dy } => {
                let within = |amount: i32| amount.clamp(-FURTHEST_SCROLL, FURTHEST_SCROLL);
                Some(Command::Scroll { dy: within(dy), dx: within(dx), at: Some(at.point()?) })
            }
            Self::Press { keys } => KeyChord::parse(&keys).map(Command::Press),
            Self::Type { text } if !text.is_empty() && text.chars().count() <= LONGEST_TEXT => {
                Some(Command::Text(text))
            }
            _ => None,
        }
    }
}

async fn act(State(app): State<Arc<App>>, Json(act): Json<Act>) -> Result<StatusCode, Refusal> {
    let command = act.command().ok_or((StatusCode::BAD_REQUEST, "This cannot be done.".to_owned()))?;
    off_this_thread(move || app.desk.act(command)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Runs what may take a while without holding up the other pages.
async fn off_this_thread<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, Refusal> {
    let done = tokio::task::spawn_blocking(work).await.unwrap_or_else(|error| Err(error.to_string()));
    done.map_err(|reason| (StatusCode::SERVICE_UNAVAILABLE, reason))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DisplayInfo, Speaker, State as Doing};
    use axum::http::Method;
    use osd_capture::PixelLayout;
    use serde_json::{Value, json};
    use tower::ServiceExt as _;

    /// A Mac with a screen in one colour that writes down what is done to it.
    #[derive(Default)]
    struct FakeDesk {
        colour: std::sync::atomic::AtomicU8,
        views: Mutex<Vec<View>>,
        done: Mutex<Vec<String>>,
    }

    impl FakeDesk {
        fn note(&self, what: String) {
            self.done.lock().expect("the notes").push(what);
        }

        fn done(&self) -> Vec<String> {
            std::mem::take(&mut *self.done.lock().expect("the notes"))
        }
    }

    impl Desk for FakeDesk {
        fn look(&self, view: &View) -> Result<Pixels, String> {
            self.views.lock().expect("the views").push(*view);
            if view.display > 2 {
                return Err("There is no such display.".to_owned());
            }
            let layout = PixelLayout { width: 64, height: 32, bytes_per_row: 256, bytes_per_pixel: 4 };
            Ok(Pixels { layout, data: vec![self.colour.load(Ordering::SeqCst); 256 * 32] })
        }

        fn ask(&self, text: String) {
            self.note(format!("ask {text}"));
        }

        fn stop(&self) {
            self.note("stop".to_owned());
        }

        fn act(&self, command: Command) -> Result<(), String> {
            self.note(format!("{command:?}"));
            Ok(())
        }

        fn on_watched(&self, is_watched: bool) {
            self.note(format!("watched {is_watched}"));
        }
    }

    struct Site {
        desk: Arc<FakeDesk>,
        hub: Arc<Hub>,
        key: AccessKey,
        router: Router,
    }

    fn site() -> Site {
        let (desk, hub) = (Arc::new(FakeDesk::default()), Arc::new(Hub::default()));
        let key = AccessKey::generate().expect("random numbers");
        let router = router(Arc::clone(&desk) as Arc<dyn Desk>, Arc::clone(&hub), key.clone());
        Site { desk, hub, key, router }
    }

    impl Site {
        async fn send(&self, request: axum::http::request::Builder, body: &str) -> Response {
            let request = request.header(header::CONTENT_TYPE, "application/json");
            let request = request.body(Body::from(body.to_owned())).expect("a request");
            self.router.clone().oneshot(request).await.expect("an answer")
        }

        async fn get(&self, address: &str) -> Response {
            self.send(with_key(&self.key, Method::GET, address), "").await
        }

        async fn post(&self, address: &str, body: Value) -> Response {
            self.send(with_key(&self.key, Method::POST, address), &body.to_string()).await
        }
    }

    fn with_key(key: &AccessKey, method: Method, address: &str) -> axum::http::request::Builder {
        let builder = Request::builder().method(method).uri(address);
        builder.header(header::AUTHORIZATION, format!("Bearer {}", key.as_str()))
    }

    async fn body(response: Response) -> Bytes {
        axum::body::to_bytes(response.into_body(), usize::MAX).await.expect("a body")
    }

    fn picture_number(response: &Response) -> String {
        response.headers()["x-picture"].to_str().expect("a number").to_owned()
    }

    #[tokio::test]
    async fn the_page_opens_without_a_key_and_nothing_else_does() {
        let site = site();
        for (address, kind, _) in FILES {
            let page = site.send(Request::builder().uri(address), "").await;
            assert_eq!(page.status(), StatusCode::OK, "{address}");
            assert_eq!(page.headers()[header::CONTENT_TYPE], kind);
            assert_eq!(page.headers()[header::CONTENT_SECURITY_POLICY], POLICY);
        }
        let other = AccessKey::generate().expect("random numbers");
        for (method, address) in [
            (Method::GET, "/api/news"),
            (Method::GET, "/api/screen?page=1&display=1&width=640"),
            (Method::POST, "/api/ask"),
            (Method::POST, "/api/stop"),
            (Method::POST, "/api/act"),
        ] {
            let bare = Request::builder().method(method.clone()).uri(address);
            assert_eq!(site.send(bare, "{}").await.status(), StatusCode::UNAUTHORIZED, "{address}");
            let wrong = with_key(&other, method, address);
            assert_eq!(site.send(wrong, "{}").await.status(), StatusCode::UNAUTHORIZED, "{address}");
        }
        assert_eq!(site.desk.done(), Vec::<String>::new());
    }

    #[tokio::test]
    async fn requests_and_what_the_person_does_reach_the_mac() {
        let site = site();
        let asked = site.post("/api/ask", json!({ "text": " Відкрий пошту \n" })).await;
        assert_eq!(asked.status(), StatusCode::NO_CONTENT);
        site.post("/api/stop", json!({})).await;
        for act in [
            json!({ "type": "click", "at": { "display": 2, "x": 10, "y": 20.5 }, "count": 2 }),
            json!({ "type": "click", "at": { "display": 1, "x": 1, "y": 2 }, "button": "right", "count": 1 }),
            json!({ "type": "scroll", "at": { "display": 1, "x": 1, "y": 2 }, "dx": 0, "dy": 99999 }),
            json!({ "type": "press", "keys": "cmd+c" }),
            json!({ "type": "type", "text": "пароль" }),
        ] {
            assert_eq!(site.post("/api/act", act.clone()).await.status(), StatusCode::NO_CONTENT, "{act}");
        }
        let click = |button, count, at| Command::Click { button, count, at: Some(at) };
        let expected = [
            click(MouseButton::Left, 2, Point::on_display(2, 10.0, 20.5)),
            click(MouseButton::Right, 1, Point::new(1.0, 2.0)),
            Command::Scroll { dy: FURTHEST_SCROLL, dx: 0, at: Some(Point::new(1.0, 2.0)) },
            Command::Press(KeyChord::parse("cmd+c").expect("keys")),
            Command::Text("пароль".to_owned()),
        ];
        let expected = expected.map(|command| format!("{command:?}"));
        let done = site.desk.done();
        assert_eq!(done[..2], ["ask Відкрий пошту", "stop"]);
        assert_eq!(done[2..], expected);
    }

    #[tokio::test]
    async fn what_makes_no_sense_is_turned_down() {
        let site = site();
        for act in [
            json!({ "type": "click", "at": { "display": 1, "x": 1, "y": 2 }, "count": 9 }),
            json!({ "type": "click", "at": { "display": 0, "x": 1, "y": 2 }, "count": 1 }),
            json!({ "type": "drag", "path": [{ "display": 1, "x": 1, "y": 2 }] }),
            json!({ "type": "press", "keys": "nothing" }),
            json!({ "type": "type", "text": "" }),
        ] {
            assert_eq!(site.post("/api/act", act.clone()).await.status(), StatusCode::BAD_REQUEST, "{act}");
        }
        assert!(site.post("/api/act", json!({ "type": "run" })).await.status().is_client_error());
        assert_eq!(site.post("/api/ask", json!({ "text": "  " })).await.status(), StatusCode::BAD_REQUEST);
        for view in [
            "display=0&width=640",
            "display=1&width=9",
            "display=1&width=640&region=1,2,3",
            "display=1&width=640&region=9,0,1,5",
            "display=1&width=640&region=0,0,NaN,5",
        ] {
            let refused = site.get(&format!("/api/screen?page=1&{view}")).await;
            assert_eq!(refused.status(), StatusCode::BAD_REQUEST, "{view}");
        }
        assert_eq!(site.desk.done(), Vec::<String>::new());
    }

    #[tokio::test(start_paused = true)]
    async fn the_screen_is_sent_when_it_changes() {
        let site = site();
        let first = site.get("/api/screen?page=7&display=1&width=640").await;
        assert_eq!(first.status(), StatusCode::OK);
        assert_eq!(first.headers()["x-size"], "64x32");
        let number = picture_number(&first);
        let same = format!("/api/screen?page=7&display=1&width=640&have={number}");
        assert_eq!(site.get(&same).await.status(), StatusCode::NO_CONTENT, "nothing changed for long");
        let (waiting, ()) = tokio::join!(site.get(&same), async {
            tokio::time::sleep(LOOK_PAUSE * 3).await;
            site.desk.colour.store(200, Ordering::SeqCst);
        });
        assert_eq!(waiting.status(), StatusCode::OK);
        assert_ne!(picture_number(&waiting), number);
    }

    #[tokio::test]
    async fn another_view_or_a_picture_that_was_lost_is_sent_whole() {
        let site = site();
        let number = picture_number(&site.get("/api/screen?page=7&display=1&width=640").await);
        for again in [
            format!("page=7&display=1&width=640&region=10,20,300,200&have={number}"),
            "page=7&display=1&width=640&region=10,20,300,200&have=99".to_owned(),
            format!("page=8&display=1&width=640&have={number}"),
        ] {
            let answer = site.get(&format!("/api/screen?{again}")).await;
            assert_eq!(answer.status(), StatusCode::OK, "{again}");
        }
        let region = Region { left: 10.0, top: 20.0, right: 300.0, bottom: 200.0 };
        let views = site.desk.views.lock().expect("the views").clone();
        assert_eq!(views[1], View { display: 1, region: Some(region), width: 640 });
        let gone = site.get("/api/screen?page=7&display=3&width=640").await;
        assert_eq!(gone.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body(gone).await, "There is no such display.");
    }

    #[tokio::test(start_paused = true)]
    async fn a_page_hears_everything_first_and_then_the_news() {
        use futures_util::StreamExt as _;
        let site = site();
        site.hub.set_displays(vec![DisplayInfo {
            number: 1,
            name: "Mac".to_owned(),
            width: 1280.0,
            height: 832.0,
        }]);
        let mut lines = site.get("/api/news").await.into_body().into_data_stream();
        let mut next = async || -> Value {
            let line = lines.next().await.expect("news").expect("a line");
            assert!(line.ends_with(b"\n"));
            serde_json::from_slice(&line).expect("json")
        };
        let hello = next().await;
        assert_eq!((&hello["type"], &hello["displays"][0]["name"]), (&json!("hello"), &json!("Mac")));
        assert_eq!(site.desk.done(), ["watched true"]);
        site.hub.set_state(Doing::Thinking);
        site.hub.say(Speaker::Assistant, "Готово.");
        assert_eq!(next().await, json!({ "type": "state", "state": "thinking" }));
        assert_eq!(next().await, json!({ "type": "line", "from": "assistant", "text": "Готово." }));
        assert_eq!(next().await, json!({ "type": "ping" }), "after a while without news");
        drop(lines);
        assert_eq!(site.desk.done(), ["watched false"]);
    }

    #[test]
    fn a_page_that_is_open_when_the_server_ends_no_longer_watches() {
        use std::io::{BufRead as _, Write as _};
        let desk = Arc::new(FakeDesk::default());
        let key = AccessKey::generate().expect("random numbers");
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a port");
        let address = listener.local_addr().expect("its address");
        let server = Server::on(listener, Arc::clone(&desk) as Arc<dyn Desk>, Arc::default(), key.clone());
        let server = server.expect("a server");
        let mut page = std::net::TcpStream::connect(address).expect("a connection");
        page.set_read_timeout(Some(Duration::from_secs(10))).expect("a time limit");
        let key = key.as_str();
        write!(page, "GET /api/news HTTP/1.1\r\nHost: mac\r\nAuthorization: Bearer {key}\r\n\r\n")
            .expect("a request");
        let mut lines = std::io::BufReader::new(page).lines();
        let is_hello = |line: &str| line.contains(r#""type":"hello""#);
        assert!(lines.any(|line| is_hello(&line.expect("a line"))));
        assert_eq!(desk.done(), ["watched true"]);
        drop(server);
        assert_eq!(desk.done(), ["watched false"]);
        assert!(lines.all(|line| line.is_ok()), "the connection is closed");
    }

    #[test]
    fn the_key_stands_where_browsers_do_not_send_it() {
        let key = AccessKey::generate().expect("random numbers");
        let link = link("https://mac.tail1234.ts.net:47590", &key);
        assert_eq!(link, format!("https://mac.tail1234.ts.net:47590/#{}", key.as_str()));
    }
}
