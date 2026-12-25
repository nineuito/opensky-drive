//! The engine a session runs on: a model that reads and writes, with this Mac's own hearing and
//! voice, or a realtime model that hears and speaks by itself. The first kind can be changed for
//! another one while the session goes on.

use super::adviser::Adviser;
use crate::accounts::Accounts;
use crate::brains::{self, Kind};
use crate::status_item::{BrainsShown, ModelShown, PlanShown};
use crate::{StartOptions, brain_dialog, session_log, setup};
use dispatch2::DispatchQueue;
use objc2::MainThreadMarker;
use osd_engine::chatgpt::{PlanModel, SignInError};
use osd_engine::local::{Asides, Engine, Failure, NameNotes, ServiceConfig};
use osd_engine::manner::SharedManner;
use osd_engine::protocol::SessionSettings;
use osd_engine::realtime::{self, RealtimeConfig, SessionEnd};
use osd_engine::reply_mode::SharedReplyMode;
use osd_engine::{EngineError, EngineEvent, EngineInput};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::watch;

/// How much the model thinks when it brings the memory up to date. Nobody waits for it.
const MEMORY_EFFORT: &str = "medium";

/// What an engine is started with.
#[derive(Debug)]
pub enum BrainConfig {
    /// A model that reads and writes.
    Local {
        /// The model that should answer.
        chosen: watch::Receiver<ServiceConfig>,
        /// Instructions and tools.
        settings: SessionSettings,
        /// The language and the voice of the replies.
        manner: SharedManner,
        /// Explains the names in what the person says.
        names: NameNotes,
        /// The folder of the models that hear and speak; `None` for a session without sound.
        models: Option<PathBuf>,
    },
    /// A model of the OpenAI Realtime API.
    Realtime(RealtimeConfig),
}

/// A running engine. What it loaded is kept from one session to the next.
#[derive(Debug)]
pub enum Brain {
    /// A model that reads and writes.
    Local(Box<Engine>),
    /// A model of the OpenAI Realtime API, which starts anew with every session.
    Realtime(RealtimeConfig, SharedReplyMode),
}

impl Brain {
    /// Gets the engine ready.
    ///
    /// # Errors
    /// Returns an error when the service cannot be reached or does not let requests in.
    pub async fn start(config: BrainConfig, reply_mode: SharedReplyMode) -> Result<Self, EngineError> {
        Ok(match config {
            BrainConfig::Local { chosen, settings, manner, names, models } => {
                let engine = Engine::start(chosen, settings, reply_mode, manner, names, models.as_deref());
                Self::Local(Box::new(engine.await?))
            }
            BrainConfig::Realtime(config) => Self::Realtime(config, reply_mode),
        })
    }

    /// Runs one session until `inputs` closes or it ends by itself.
    ///
    /// # Errors
    /// Returns an error when the connection cannot be opened or breaks, or when this Mac's own
    /// hearing and voice cannot be had.
    pub async fn run_session(
        &mut self,
        inputs: &mut UnboundedReceiver<EngineInput>,
        on_event: &mut (dyn FnMut(EngineEvent) -> bool + Send),
    ) -> Result<SessionEnd, EngineError> {
        match self {
            Self::Local(engine) => engine.run_session(inputs, on_event).await,
            Self::Realtime(config, reply_mode) => {
                realtime::run_session(config.clone(), reply_mode.clone(), inputs, on_event).await
            }
        }
    }
}

/// Something that changes along with the model that answers. Copies share it.
#[derive(Debug, Clone)]
pub struct Slot<T>(Arc<Mutex<T>>);

impl<T: Clone> Slot<T> {
    /// A slot with `value` in it.
    pub fn new(value: T) -> Self {
        Self(Arc::new(Mutex::new(value)))
    }

    /// What is in it now.
    pub fn get(&self) -> T {
        self.lock().clone()
    }

    fn set(&self, value: T) {
        *self.lock() = value;
    }

    fn lock(&self) -> MutexGuard<'_, T> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Which model answers in a session with this Mac's own hearing and voice, and which ones are
/// asked beside it.
#[derive(Debug)]
pub struct Brains {
    accounts: Arc<Accounts>,
    /// How much the models think, if the person said so.
    effort: Option<String>,
    chosen: watch::Sender<ServiceConfig>,
    answering: Slot<String>,
    /// Asked to bring the memory up to date.
    memory: Slot<Asides>,
    /// Asked to plan lessons.
    lessons: Slot<Adviser>,
    /// The person is signing in to ChatGPT in their browser.
    is_signing_in: AtomicBool,
    /// They no longer want to.
    has_given_up: AtomicBool,
    /// They have signed in, and are told once a model of their plan answers.
    is_plan_new: AtomicBool,
    /// They are being told that their plan is used up.
    is_plan_dialog_open: AtomicBool,
    /// Keeps the model that answers for later sessions.
    save: fn(&str) -> std::io::Result<()>,
}

impl Brains {
    /// Has the model that `options` name answer first.
    ///
    /// # Errors
    /// Returns an error when what the model needs is missing.
    pub fn new(accounts: Arc<Accounts>, options: &StartOptions) -> anyhow::Result<Self> {
        let effort = options.effort.clone();
        let config = config(&accounts, options.model(), effort.as_deref())?;
        let lessons = ServiceConfig {
            access: config.access.clone(),
            model: options.lesson_model().to_owned(),
            effort: options.lesson_effort().unwrap_or(options.kind().lesson_effort()).to_owned(),
        };
        let memory = Slot::new(Asides::new(&memory_config(&config))?);
        let lessons = Slot::new(Adviser::Asides(Asides::new(&lessons)?));
        let answering = Slot::new(config.model.clone());
        let chosen = watch::Sender::new(config);
        Ok(Self {
            accounts,
            effort,
            chosen,
            answering,
            memory,
            lessons,
            is_signing_in: AtomicBool::new(false),
            has_given_up: AtomicBool::new(false),
            is_plan_new: AtomicBool::new(false),
            is_plan_dialog_open: AtomicBool::new(false),
            save: brains::save,
        })
    }

    /// Tells an engine which model should answer, now and when that changes.
    pub fn chosen(&self) -> watch::Receiver<ServiceConfig> {
        self.chosen.subscribe()
    }

    /// The model that answers now.
    pub fn answering(&self) -> String {
        self.answering.get()
    }

    /// The model that brings the memory up to date.
    pub fn memory(&self) -> Slot<Asides> {
        self.memory.clone()
    }

    /// The model that plans lessons.
    pub fn lessons(&self) -> Slot<Adviser> {
        self.lessons.clone()
    }

    /// The person chose `model`. The one before it goes on until this one can answer.
    pub fn choose(&self, model: &str) {
        if model != self.answering() || model != self.chosen.borrow().model {
            self.switch_to(model);
        }
    }

    fn switch_to(&self, model: &str) {
        match config(&self.accounts, model, self.effort.as_deref()) {
            Ok(config) => {
                session_log::record("brain", &format!("{model} was chosen"));
                // The engine stops listening only when the process ends.
                let _ = self.chosen.send(config);
            }
            Err(error) => tracing::warn!(model, error = format!("{error:#}"), "cannot be chosen"),
        }
    }

    /// Takes note that `model` answers from now on: it does so in later sessions too, and others
    /// of its kind are asked beside it.
    pub fn switched(&self, model: &str) {
        self.answering.set(model.to_owned());
        if let Err(error) = (self.save)(model) {
            tracing::warn!(%error, "the choice of the model could not be saved");
        }
        if let Err(error) = self.follow(model) {
            tracing::warn!(error = format!("{error:#}"), "the models asked beside the one before stay");
        }
        if self.is_plan_new.swap(false, Ordering::SeqCst) && Kind::of(model) == Kind::ChatGpt {
            brain_dialog::show_soon(brain_dialog::show_plan_in_use);
        }
    }

    /// Has the memory and the lessons go over to models of the same kind as `model`.
    fn follow(&self, model: &str) -> anyhow::Result<()> {
        let config = config(&self.accounts, model, None)?;
        let kind = Kind::of(model);
        self.memory.set(Asides::new(&memory_config(&config))?);
        self.lessons.set(Adviser::Asides(Asides::new(&ServiceConfig {
            access: config.access,
            model: kind.lesson_model().to_owned(),
            effort: kind.lesson_effort().to_owned(),
        })?));
        Ok(())
    }

    /// Tells the person why `model` does not answer.
    pub fn not_switched(&self, model: &str, failure: Failure) {
        self.is_plan_new.store(false, Ordering::SeqCst);
        let (title, answering) = (self.title(model), self.title(&self.answering()));
        brain_dialog::show_soon(move |mtm| {
            brain_dialog::show_not_switched(mtm, &title, &failure, &answering);
        });
    }

    /// Has the person sign in to ChatGPT with their browser, and then a model of their plan
    /// answer.
    pub fn sign_in(self: &Arc<Self>) {
        if self.is_signing_in.swap(true, Ordering::SeqCst) {
            return;
        }
        self.has_given_up.store(false, Ordering::SeqCst);
        let brains = Arc::clone(self);
        std::thread::spawn(move || {
            let open = |address: &str| {
                let address = address.to_owned();
                DispatchQueue::main().exec_async(move || setup::open_address(&address));
            };
            let is_wanted = || !brains.has_given_up.load(Ordering::SeqCst);
            let signed_in = brains.accounts.chatgpt().sign_in(open, is_wanted);
            brains.is_signing_in.store(false, Ordering::SeqCst);
            match signed_in {
                Ok(()) => {
                    session_log::record("brain", "signed in to ChatGPT");
                    brains.is_plan_new.store(true, Ordering::SeqCst);
                    brains.switch_to(&brains::first_of_plan(&brains.accounts.chatgpt().models()));
                }
                Err(SignInError::GivenUp) => {}
                Err(error) => {
                    let reason = error.to_string();
                    session_log::record("brain", &format!("not signed in to ChatGPT: {reason}"));
                    brain_dialog::show_soon(move |mtm| brain_dialog::show_sign_in_failure(mtm, &reason));
                }
            }
        });
    }

    /// Gives up waiting for the browser.
    pub fn cancel_sign_in(&self) {
        self.has_given_up.store(true, Ordering::SeqCst);
    }

    /// Asks which models the person's plan has by now, if they are signed in.
    pub fn refresh_plan(&self) {
        let account = self.accounts.chatgpt().clone();
        if account.is_signed_in() {
            std::thread::spawn(move || {
                if let Err(error) = account.refresh_models() {
                    tracing::warn!(%error, "the models of the plan are the ones known before");
                }
            });
        }
    }

    /// Tells the person that their plan is used up, and lets them go on with Claude.
    pub fn plan_used_up(self: &Arc<Self>) {
        if self.is_plan_dialog_open.swap(true, Ordering::SeqCst) {
            return;
        }
        let brains = Arc::clone(self);
        brain_dialog::show_soon(move |mtm| {
            if brain_dialog::should_leave_plan(mtm) {
                brains.choose_with_key(mtm, brains::CLAUDE);
            }
            brains.is_plan_dialog_open.store(false, Ordering::SeqCst);
        });
    }

    /// Has `model` answer, after asking the person for the key it needs if there is none.
    pub fn choose_with_key(&self, mtm: MainThreadMarker, model: &str) {
        if let Some(provider) = Kind::of(model).key_provider()
            && self.accounts.key(provider).is_err()
        {
            let Some(key) = setup::ask_for_key_in_session(mtm, provider) else { return };
            self.accounts.use_key(provider, key);
        }
        self.choose(model);
    }

    /// Signs the person out of ChatGPT, unless a model of their plan answers.
    pub fn sign_out(&self) {
        if Kind::of(&self.answering()) != Kind::ChatGpt {
            let account = self.accounts.chatgpt().clone();
            // It takes a moment: the service is told.
            std::thread::spawn(move || account.sign_out());
            session_log::record("brain", "signed out of ChatGPT");
        }
    }

    /// What the menu shows.
    pub fn shown(&self) -> BrainsShown {
        let account = self.accounts.chatgpt();
        let plan = if self.is_signing_in.load(Ordering::SeqCst) {
            PlanShown::SigningIn
        } else if account.is_signed_in() {
            let shown = |model: PlanModel| ModelShown { name: model.slug, title: model.name };
            PlanShown::SignedIn {
                person: account.email(),
                models: account.models().into_iter().map(shown).collect(),
            }
        } else {
            PlanShown::SignedOut
        };
        let answering = self.answering();
        let claude = self.paid_by_use(Kind::Claude, &[brains::CLAUDE], &answering);
        let openai = self.paid_by_use(Kind::OpenAi, &brains::OF_KEY.map(|(name, _)| name), &answering);
        BrainsShown { claude, openai, plan, answering }
    }

    /// The models of a `kind` that an API key pays for: the `usual` ones, and the one that answers
    /// if another one of them was named when the app was started.
    fn paid_by_use(&self, kind: Kind, usual: &[&str], answering: &str) -> Vec<ModelShown> {
        let is_another = Kind::of(answering) == kind && !usual.contains(&answering);
        let names = usual.iter().copied().chain(is_another.then_some(answering));
        names.map(|name| ModelShown { name: name.to_owned(), title: self.title(name) }).collect()
    }

    /// What the person knows `model` as.
    fn title(&self, model: &str) -> String {
        if model == brains::CLAUDE {
            return brains::CLAUDE_TITLE.to_owned();
        }
        if let Some((_, title)) = brains::OF_KEY.iter().find(|(name, _)| *name == model) {
            return (*title).to_owned();
        }
        let of_plan = self.accounts.chatgpt().models().into_iter().find(|known| known.slug == model);
        of_plan.map_or_else(|| model.to_owned(), |known| known.name)
    }
}

/// How `model` is asked.
fn config(accounts: &Accounts, model: &str, effort: Option<&str>) -> anyhow::Result<ServiceConfig> {
    let effort = effort.unwrap_or(brains::USUAL_EFFORT).to_owned();
    Ok(ServiceConfig { access: accounts.access(model)?, model: model.to_owned(), effort })
}

/// How the memory is brought up to date beside the model of `answering`.
fn memory_config(answering: &ServiceConfig) -> ServiceConfig {
    let model = match Kind::of(&answering.model) {
        Kind::ChatGpt => brains::BESIDE_PLAN,
        Kind::OpenAi => brains::BESIDE_KEY,
        _ => &answering.model,
    };
    ServiceConfig {
        access: answering.access.clone(),
        model: model.to_owned(),
        effort: MEMORY_EFFORT.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::tests::accounts;
    use clap::Parser;
    use osd_engine::local::Access;

    const PLAN: &[(&str, &str)] = &[("gpt-6-luna", "GPT-6 Luna"), ("gpt-6.1-terra", "GPT-6.1 Terra")];

    #[derive(Parser)]
    struct Start {
        #[command(flatten)]
        options: StartOptions,
    }

    /// Those of a session started with `arguments` by a person whose plan has the models `plan`.
    fn brains(arguments: &[&str], plan: &[(&str, &str)]) -> Brains {
        let options = Start::parse_from([&["start"], arguments].concat()).options;
        let brains = Brains::new(Arc::new(accounts(plan)), &options).expect("brains");
        Brains { save: |_| Ok(()), ..brains }
    }

    fn titles(models: &[ModelShown]) -> Vec<&str> {
        models.iter().map(|model| &*model.title).collect()
    }

    #[test]
    fn a_chosen_model_is_told_to_the_engine_and_answers_once_that_says_so() {
        let brains = brains(&[], PLAN);
        let mut chosen = brains.chosen();
        brains.choose("gpt-6.1-terra");
        assert!(chosen.has_changed().expect("brains"));
        assert_eq!(chosen.borrow_and_update().model, "gpt-6.1-terra");
        assert_eq!(brains.answering(), "claude-haiku-5-5");
        brains.switched("gpt-6.1-terra");
        assert_eq!(brains.answering(), "gpt-6.1-terra");
    }

    #[test]
    fn choosing_the_model_that_answers_changes_nothing_unless_another_one_is_coming() {
        let brains = brains(&[], PLAN);
        let mut chosen = brains.chosen();
        brains.choose("claude-haiku-5-5");
        assert!(!chosen.has_changed().expect("brains"));
        brains.choose("gpt-6-luna");
        brains.choose("claude-haiku-5-5");
        assert_eq!(chosen.borrow_and_update().model, "claude-haiku-5-5");
    }

    #[test]
    fn a_model_that_cannot_be_let_in_is_not_chosen() {
        let brains = brains(&[], &[]);
        let chosen = brains.chosen();
        brains.choose("gpt-6-luna");
        assert!(!chosen.has_changed().expect("brains"));
    }

    #[test]
    fn the_effort_the_person_asked_for_holds_for_later_models_too() {
        let brains = brains(&["--effort", "high"], PLAN);
        brains.choose("gpt-6-luna");
        assert_eq!(brains.chosen().borrow().effort, "high");
    }

    #[test]
    fn the_memory_and_the_lessons_follow_the_model_that_answers() {
        let brains = brains(&[], PLAN);
        let (memory, lessons) = (brains.memory(), brains.lessons());
        assert_eq!(memory.get().model(), "claude-haiku-5-5");
        assert!(memory.get().is_paid_by_use() && lessons.get().is_paid_by_use());
        brains.switched("gpt-6.1-terra");
        assert_eq!((memory.get().model(), lessons.get().model()), ("gpt-6-luna", "gpt-6-luna"));
        assert!(!memory.get().is_paid_by_use() && !lessons.get().is_paid_by_use());
        brains.switched("openai/gpt-6.1-terra");
        assert_eq!((memory.get().model(), lessons.get().model()), ("gpt-6-luna", "gpt-6-luna"));
        assert!(memory.get().is_paid_by_use() && lessons.get().is_paid_by_use());
        brains.switched("claude-haiku-5-5");
        assert_eq!(memory.get().model(), "claude-haiku-5-5");
    }

    #[test]
    fn the_menu_shows_what_there_is_to_choose_from() {
        let shown = brains(&[], &[]).shown();
        assert_eq!(titles(&shown.claude), ["Claude Haiku 5.5"]);
        assert_eq!(titles(&shown.openai), ["GPT-6.1 Terra (API key)", "GPT-6.2 Sol (API key)"]);
        assert_eq!((shown.plan, &*shown.answering), (PlanShown::SignedOut, "claude-haiku-5-5"));

        let shown = brains(&["--model", "gpt-6-luna"], PLAN).shown();
        assert_eq!(shown.answering, "gpt-6-luna");
        let PlanShown::SignedIn { person, models } = shown.plan else { panic!("they are signed in") };
        assert_eq!(person.as_deref(), Some("me@example.org"));
        assert_eq!(titles(&models), ["GPT-6 Luna", "GPT-6.1 Terra"]);

        let shown = brains(&["--model", "claude-sonnet-5-6"], &[]).shown();
        assert_eq!(titles(&shown.claude), ["Claude Haiku 5.5", "claude-sonnet-5-6"]);

        let shown = brains(&["--model", "openai/gpt-6-luna"], &[]).shown();
        assert_eq!(titles(&shown.claude), ["Claude Haiku 5.5"]);
        assert_eq!(shown.openai.last().map(|model| &*model.title), Some("openai/gpt-6-luna"));
    }

    #[test]
    fn a_model_of_the_plan_and_the_same_one_paid_by_use_are_told_apart() {
        let brains = brains(&["--model", "gpt-6.1-terra"], PLAN);
        let chosen = brains.chosen();
        assert!(matches!(chosen.borrow().access, Access::ChatGptPlan(_)));
        brains.choose("openai/gpt-6.1-terra");
        assert!(matches!(chosen.borrow().access, Access::OpenAiKey(_)));
        let shown = brains.shown();
        let PlanShown::SignedIn { models, .. } = shown.plan else { panic!("they are signed in") };
        let all: Vec<_> = shown.claude.iter().chain(&shown.openai).chain(&models).collect();
        for (index, model) in all.iter().enumerate() {
            let is_told_apart = |other: &&ModelShown| other.name != model.name && other.title != model.title;
            assert!(all[index + 1..].iter().all(is_told_apart), "{model:?}");
        }
    }

    #[test]
    fn nobody_is_signed_out_while_their_plan_answers() {
        let brains = brains(&["--model", "gpt-6-luna"], PLAN);
        brains.sign_out();
        assert!(brains.accounts.chatgpt().is_signed_in());
    }
}
