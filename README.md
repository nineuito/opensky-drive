<p align="center">
  <img src="assets/readme/hero.svg" width="100%" alt="OpenSky Drive: talk to your Mac in whatever mix of languages you think in. An example: you say, half in Ukrainian and half in English, 'Open the Rust book and show me where it covers ownership', and it opens the page, searches it, draws a frame around the chapter and says which one it is.">
</p>

<p align="center">
  <a href="https://github.com/nineuito/opensky-drive/actions/workflows/ci.yml"><img src="https://github.com/nineuito/opensky-drive/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <img src="https://img.shields.io/badge/Rust-1.94%2B-2f7bff?logo=rust&logoColor=white" alt="Rust 1.94 or later">
  <img src="https://img.shields.io/badge/macOS-14%2B-0a1840?logo=apple&logoColor=white" alt="macOS 14 or later">
  <a href="#licence"><img src="https://img.shields.io/badge/licence-MIT%20or%20Apache--2.0-b9d9ff" alt="MIT or Apache-2.0"></a>
  <img src="https://img.shields.io/badge/status-experimental-ff6a1a" alt="Experimental">
</p>

OpenSky Drive is a voice assistant that shares your Mac. You talk to it, and mix Ukrainian, Russian
and English as you like. It sees your screens, answers out loud in the language you speak, moves the
pointer, types, and draws on the screen to point things out. There is no chat window: just your
voice, and a small bar at the top of the screen that shows what it heard and what it is doing.

It is a fork of **[OpenSkyDrive](https://github.com/OpenSkyDrive/openskydrive)**, an open-source
assistant for macOS written in Rust. The original streams your microphone to OpenAI's Realtime API
and speaks English. This fork keeps its hands and eyes, and changes how it hears, thinks and
remembers, and where you can reach it from.

<p align="center">
  <a href="#what-this-fork-adds">What this fork adds</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#what-the-original-brings">What the original brings</a> ·
  <a href="#install">Install</a> ·
  <a href="#safety">Safety</a> ·
  <a href="GUIDE.md">Guide</a>
</p>

## What this fork adds

| | The original | This fork |
|---|---|---|
| **Hearing and voice** | In the cloud: the microphone goes to OpenAI | On the Mac, most of it on the Neural Engine. The sound of your microphone stays there |
| **Languages** | English | Ukrainian, Russian, English, and all three in one sentence. It answers in the one you speak |
| **Names** | As the cloud hears them | The apps, folders and projects of this Mac are known by their sound, in either alphabet |
| **On the screen** | A cursor that flies around, and a menu | A bar beside the camera: what it heard, what it does, a button that stops it. The settings have a window |
| **Who thinks** | OpenAI Realtime, with an API key | Claude or GPT with an API key, or GPT as a part of your ChatGPT plan. The original's engine works too |
| **Changing the model** | Before the start | In the settings, in the middle of a conversation. The new one takes over the task |
| **Memory** | One conversation | Months: a journal, sessions and facts in one file on the Mac |
| **Screens** | The main display | Every display, an iPad over Sidecar included |
| **Away from the desk** | Nothing | A page on your phone: live screens, written requests, your own taps and typing |
| **A picture of the screen** | About 150 ms | About 55 ms |
| **After a rebuild** | macOS asks for its permissions again | A signing identity of your own keeps them |

That is 27,000 more lines of Rust, 94,000 in all, and three new crates:
[`osd-speech`](crates/osd-speech), [`osd-memory`](crates/osd-memory) and
[`osd-remote`](crates/osd-remote). There are 2,549 tests, 397 more than in the original, and none
needs the internet, a permission or a live service. The [changelog](CHANGELOG.md) has every change.

### It stays out of the way

<img src="assets/readme/bar.png" width="100%" alt="The bar in four moments, each hanging from the top edge of the screen with the wing, a microphone, a gear and a cross. It listens. What it heard: 'Open work and start the Aurora project.' What it is doing: step 2 of 3 of a task, typing, with a button that stops it. What it says: 'Aurora is running. I opened it in Safari beside the editor.' Beside them the settings window: the voice, the language of the answers, the model and what it has cost, asking before risky clicks, names it should know, the memory and the phone.">

The bar sits in the menu bar's row of the main display, around the camera, and grows only while
there is something to tell. A click on the wing lets you write instead of speaking. Beside it are a
switch for the microphone, the settings, and a cross that closes the app. Saying "end the
conversation" closes it too. [More about the bar](GUIDE.md#the-bar)

### It remembers

<img src="assets/readme/memory.svg" width="100%" alt="Memory in three layers. The journal holds everything that happened with its time, for half a year. The session has a line for each thing that was done. The facts are what matters later, at most 40. The next day you say 'Open what we did in the first hour', and it opens the estimate.">

One conversation that lasts all day would grow slower and dearer with every request, and still lose
things. So the conversations with the model stay short, and what matters is kept apart from them.
The app itself writes the journal, so it holds what happened and not what a model recalls. In quiet
minutes the model goes through what is new, writes down what was done, and drops the facts that are
no longer true. [More about memory](GUIDE.md#memory)

### It goes with you

<img src="assets/readme/phone.png" width="100%" alt="The phone's page in three moments. Ask: the Mac shows a compiler's error, and below it somebody writes 'Open the Rust book at ownership'. Watch it being done: the book is open with a frame around the chapter's title, and the next request, 'Now move it to the iPad', is at work beside a Stop button. Or take over: the Mac's screen enlarged, with keys and a field for typing on the Mac.">

The phone shows the Mac's screens live. Write or dictate what to do and watch it being done, or tap,
scroll and type there yourself. The connection is your own [Tailscale](https://tailscale.com)
network, so nothing is open to the internet. [How to set it up](GUIDE.md#from-your-phone)

## How it works

<img src="assets/readme/how-it-works.svg" width="100%" alt="On your Mac, your voice goes through Silero v6, which tells speech from noise, and Parakeet v3, which writes it down in Ukrainian, Russian, English and mixes; your screens become pictures in about 55 ms. Words, pictures and what matters from memory go to the model you chose: Claude Haiku 5.5 with your Anthropic key or GPT with your ChatGPT plan. Back come words, which Supertonic 3 speaks, and command lines, which become real clicks, keys and drawings.">

1. **It writes your speech down while you speak.** The moment you pause, your words go to the model
   with a picture of the screen. If you were not done, that answer is dropped before you notice it.
2. **The model answers with words and with lines of a small command language**, such as
   `click 640,400`, `text hello`, `open Safari` or `rect 100,100,300,200 orange`.
3. **Each line is carried out the moment it arrives**, while the model is still writing the next
   one. Drawings appear in a transparent overlay that is left out of the pictures.
4. **After each batch the model gets a report** (what ran, what failed, which app is in front) and a
   fresh picture, and goes on.

The first sound of a reply comes 1.3 to 1.8 s after your last word. That was measured on an M4 with
Claude Haiku 5.5, a synthetic voice and a drawn screen.

### Worth a look in the code

- **Knowing when you are done.** [`turns.rs`](crates/osd-speech/src/turns.rs) waits half a second
  after a sentence that sounds finished, and three times as long after a word like "and" or "але".
  The answer is asked for at the first pause already, so waiting costs you nothing.
- **Names by their sound.** "Ворк" is the folder `work`, but no letter is the same.
  [`names.rs`](crates/osd-speech/src/names.rs) writes what was said and every name on the Mac down
  by sound and compares that. Only the names that were heard go to the model, never the list.
- **A session that does no I/O.** [`session.rs`](crates/osd-engine/src/local/session.rs) gets every
  bit of speech and of a reply, and says what to do about it. So being interrupted in
  mid-sentence, or a person who goes on after a pause, is an ordinary unit test.
- **Memory that is checked.** The model tidies it, but
  [`review.rs`](crates/osd-memory/src/review.rs) reads what it says before anything is kept: it can
  neither make up an address nor empty the memory.
- **Two services, one conversation.** The engine keeps it in the form Claude takes, and
  [`translation.rs`](crates/osd-engine/src/chatgpt/translation.rs) turns that into the form of
  OpenAI's Responses API and back.
- **Only what changed.** [`screen.rs`](crates/osd-remote/src/screen.rs) compares each picture for
  the phone with the last one in small squares, and sends the parts that differ.

## What the original brings

The hands and eyes are the work of [OpenSkyDrive's contributors][contributors]: the command
language, clicks and typing as real macOS events, the drawings, long tasks of many steps, the
teaching board, chess, and the wing. In this fork the wing sits in the bar and says the same there;
as a cursor that flies to where it acts it can be switched on in the settings.

<img src="assets/readme/wing.svg" width="100%" alt="The wing in six states: it rests, listens with a ring closing in, thinks with a circling dot, looks with a sweeping arc, clicks with a ripple, and speaks with waves leaving its tail.">

These clips are real sessions of the original. The request is the line at the top or bottom of each.

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="assets/demo/search.gif" alt="The assistant finds the search field on YouTube, types a query and opens the results" width="100%">
      <p><b>Finds things by description.</b> It looks for "the search field", clicks it, types and submits, in one step.</p>
    </td>
    <td width="50%" valign="top">
      <img src="assets/demo/draw.gif" alt="The assistant circles the Filters button and frames the search field on the page" width="100%">
      <p><b>Points things out.</b> Ask where something is and it draws on the screen.</p>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="assets/demo/game.gif" alt="The assistant plays 2048 with the arrow keys until a 256 tile appears" width="100%">
      <p><b>Works fast with the keyboard.</b> 2048 to a 256 tile in 20 seconds, shown at real speed.</p>
    </td>
    <td width="50%" valign="top">
      <img src="assets/demo/write.gif" alt="The assistant writes a release checklist in a TextEdit document" width="100%">
      <p><b>Writes where you are.</b> A checklist typed straight into the open document.</p>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="assets/demo/chess.gif" alt="The assistant plays a chess move by dragging a piece and explains it" width="100%">
      <p><b>Drags and explains.</b> It plays a chess move and says why. Shown at 1.5× speed.</p>
    </td>
    <td width="50%" valign="top">
      <img src="assets/demo/explain.gif" alt="The assistant draws a blackboard over a paused video to explain it" width="100%">
      <p><b>Teaches with a blackboard.</b> It explains a paused video with its own drawing. Shown at 2× speed.</p>
    </td>
  </tr>
</table>

The last two are from the original's [full voice demo](assets/demo/openskydrive-demo.mp4) (2 min
25 s, one session with the waits shortened).

## Things to say

- "Відкрий той document, що ми робили в першій годині."
- "Where do I change the wallpaper?" (it circles the place and tells you)
- "Zoom in on the top right corner and read me the time."
- "Перекинь Safari на iPad."
- "Зроби вікно меншим і постав по центру."
- "Open work, there is a project called Aurora, and start it in the terminal."
- "Говори чоловічим голосом."
- "What does this error mean?"
- "Remember that invoices go to the folder Taxes."
- "Stop." (or just start talking over it)
- "Кінець зв'язку." (it says goodbye and closes)

## Install

There are no ready downloads of this version: you build it. You need

- a Mac with Apple silicon on macOS 14 or later: hearing and speaking use its Neural Engine,
- a ChatGPT Plus or Pro plan, an [Anthropic API key](https://platform.claude.com/settings/keys)
  that Claude's answers are billed to, or an [OpenAI API key](https://platform.openai.com/api-keys)
  that GPT's are, or more than one of them,
- the Xcode command line tools (`xcode-select --install`) and [Rust](https://rustup.rs) 1.94.1
  or later. The full Xcode is not needed.

```bash
# 1. For Claude, give it your API key: write it after ANTHROPIC_API_KEY= in the new file. A key for
#    GPT goes after OPENAI_API_KEY=. Without the first one the app asks who should answer when it
#    is opened.
cp .env.example .env

# 2. Make a signing identity for this Mac, once, and build the app. macOS gives permissions to the
#    app, not to your terminal, and with this identity it keeps them when the app is rebuilt.
scripts/signing-identity.sh
scripts/bundle.sh release

# 3. Open it. Its dialogs lead you through the permissions: Accessibility (macOS 27.2 calls it
#    Device Control and Data Access), Screen Recording and Microphone. Then it listens.
scripts/osd open

# From then on, start it with this, or from Finder.
scripts/osd start
```

The app itself keeps the original's name: in System Settings and Spotlight it is OpenSkyDrive.

**The first start takes longer.** It fetches the models that hear and speak (772 MB, once, each
file compared with its checksum), and macOS prepares them for this Mac, which takes a minute or
two and happens again only after an update of macOS. The bar shows how far it is, and takes what
you write meanwhile. Later starts take about a second.

`target/OpenSkyDrive.app` opens from Finder and Spotlight too, with the same `.env`. A copy in
Applications does not see that file: it asks for your API key once and keeps it in your Mac's
keychain, which asks for your password again after a rebuild.

`scripts/bundle.sh` signs the app with the identity that `scripts/signing-identity.sh` made, or
else with the first code-signing identity in your keychain. Without either it uses an ad hoc
signature, which works, but macOS then asks for the permissions again after every rebuild. Set
`OSD_SIGN_IDENTITY` to choose an identity.

[GUIDE.md](GUIDE.md) goes on from here: the bar, the settings, the options, the phone, the command
language, and what to do when something does not work.

## Safety

> [!WARNING]
> It controls your **real** mouse and keyboard. Read [SECURITY.md](SECURITY.md) before you run it.

- Speaking, Escape twice, moving the mouse or pressing a key stops what it is doing, and every key
  and button is released.
- Commands are refused while a password manager, Keychain Access or a system password prompt is in
  front, and those apps' windows are left out of every picture.
- **Ask before clicks that pay, buy, send or delete** in the settings makes them wait until you
  allow them. It is off at first.
- It cannot click or type in its own windows: its settings are changed by you, or by asking it for
  another voice or language.
- What you say, as text, and pictures of your screens go to the company whose model answers,
  Anthropic or OpenAI, while a session runs. The sound of your microphone goes nowhere, unless you
  choose the original's engine.
- What the assistant types is logged only as a length.

This is **not a sandbox**: the model can click and type anywhere else on your Mac, and text on your
screen can influence it.

## Status

Experimental, and made for one person's Mac. Claude, GPT with an API key, the voice on the Mac and the
memory have been tried with the real models and made-up data. Signing in to ChatGPT, a used-up plan
and the change between Claude and GPT have so far been tried only against a stand-in for the service,
and the phone's page only in browsers on a Mac.

Next:

- measure the models of a ChatGPT plan, and choose the default by that,
- signed and notarized downloads, so nobody has to build from source.

## Project layout

| Path | Purpose | |
|---|---|---|
| `crates/openskydrive` | The app: `start`, `run`, `doctor`, `logs` and the rest | extended |
| `crates/osd-speech` | Hearing and voice on the Mac, and fetching their models | **new** |
| `crates/osd-memory` | The journal, the sessions and the facts | **new** |
| `crates/osd-remote` | The phone's page and the way to it | **new** |
| `crates/osd-engine` | The session with the model: Claude, GPT, or OpenAI Realtime | extended |
| `crates/osd-command` | The command language: types and parser | extended |
| `crates/osd-input` | Carries out input commands as macOS events; watches for your own key presses | extended |
| `crates/osd-capture` | Screen pictures through ScreenCaptureKit | extended |
| `crates/osd-inspect` | The frontmost app's accessibility tree as text | extended |
| `crates/osd-overlay` | The bar, the wing and the drawings | extended |
| `crates/osd-audio` | Microphone and speaker, with echo cancellation | |
| `crates/osd-board`, `crates/osd-chess`, `crates/osd-mcp` | The teaching board, chess, and apps added through MCP | |
| `packaging/`, `scripts/` | App bundle metadata, build and launch scripts | extended |

[CONTRIBUTING.md](CONTRIBUTING.md) has the rules the code follows. In short:

```bash
cargo test --workspace
cargo clippy --workspace --all-targets
cargo fmt --all --check
```

## Licence

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option,
as the original is. The history of this repository keeps every commit of the original with its
author. This project is independent and is not affiliated with OpenSkyDrive, Anthropic or OpenAI.

The models are not part of the repository; the app fetches them from Hugging Face:

| Model | By | Licence |
|---|---|---|
| [Parakeet TDT 0.6B v3](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3), [converted to Core ML](https://huggingface.co/FluidInference/parakeet-tdt-0.6b-v3-coreml) | NVIDIA, FluidInference | CC-BY-4.0 |
| [Silero VAD v6](https://github.com/snakers4/silero-vad), [converted to Core ML](https://huggingface.co/FluidInference/silero-vad-coreml) | Silero Team, FluidInference | MIT |
| [Supertonic 3](https://huggingface.co/Supertone/supertonic-3), [converted to Core ML](https://huggingface.co/FluidInference/supertonic-3-coreml) | Supertone, FluidInference | OpenRAIL-M, which forbids some uses, such as impersonating people without their consent |

What the board and the phone's page ship with is listed in
[crates/osd-board/web/THIRD_PARTY.md](crates/osd-board/web/THIRD_PARTY.md) and
[crates/osd-remote/web/THIRD_PARTY.md](crates/osd-remote/web/THIRD_PARTY.md).

[contributors]: https://github.com/OpenSkyDrive/openskydrive/graphs/contributors
