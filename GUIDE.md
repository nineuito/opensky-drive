# Guide

Everything about using OpenSky Drive. What it is and how to install it is in the
[README](README.md); what it sends where, and its limits, in [SECURITY.md](SECURITY.md).

- [Starting it](#starting-it)
- [While a session runs](#while-a-session-runs)
- [The bar](#the-bar)
- [Settings](#settings)
- [Who answers](#who-answers)
- [Memory](#memory)
- [From your phone](#from-your-phone)
- [Command language](#command-language)
- [Troubleshooting](#troubleshooting)

## Starting it

```bash
scripts/osd start                               # talk to it
scripts/osd start --say "Open Safari"           # type the first request instead of saying it
scripts/osd start --no-audio --say "Circle the Apple menu" --exit-when-idle
scripts/osd start --model gpt-6.1-terra         # let this model of your plan answer, this time
scripts/osd start --model openai/gpt-6.1-terra  # the same one, paid for with your OpenAI API key
scripts/osd start --model gpt-realtime-2.1      # the original's engine, with an OpenAI key

scripts/osd logs                                # what was said and done in the last session
scripts/osd audio-check                         # how well echo cancellation works on this Mac
scripts/osd sign-in                             # sign in to ChatGPT; sign-out ends that
scripts/osd doctor                              # the permissions, who answers, and what is missing
scripts/osd doctor --request                    # asks macOS for the permissions, without the dialogs
scripts/osd names "открой ворк"                 # which names of this Mac are heard in a phrase
scripts/osd bar-demo                            # the bar with each thing it can say; nothing is clicked
scripts/osd settings-demo                       # the settings with made-up choices; nothing is kept
scripts/osd cursor-demo                         # the assistant's cursor in every state; nothing is clicked
```

## While a session runs

- **Just talk.** A real request stops the assistant and gets an answer. Noise, a hum or a
  "wow" only pauses it for a moment, and it carries on where it was.
- **Press Escape twice** to stop it without speaking.
- **Use the mouse or keyboard yourself** and the running batch of actions is abandoned.
- **Speak any of the three languages.** It answers in the one you speak and changes along with you.
  One English name in a Ukrainian sentence does not change it.
- **Close it** by saying "end the conversation", "кінець зв'язку" or "конец связи", with the cross in
  the bar, with **Quit OpenSkyDrive** in the settings or the menu, or with Ctrl-C in the terminal.
  When you say goodbye in other words, the model decides whether you meant it. From the phone it
  cannot be closed: you could not open it again from there.

Useful `start` options: `--effort LEVEL` (how much the model thinks before it answers; `low` at
first, more is slower), `--voice NAME` (`F1` to `F5` or `M1` to `M5`), `--no-memory`,
`--picture-width PIXELS`, `--watch-seconds N` (how often to check for a changed screen; 0 turns it
off), `--no-echo-cancellation`, `--no-log`, `--no-cursor` (start without the assistant's own cursor),
`--wake-word` (sleep until it hears "hey sky"), `--update-check` (ask GitHub at start whether the
original has a newer release; installing that one replaces this version) and `--record` (lets
screen recordings see the drawings, which are hidden from them by default). `scripts/osd start
--help` lists them all.

<details>
<summary><b>The key in the keychain or in an environment variable</b></summary>

Without `.env` the key can live in the keychain. You are asked to type it; it is not shown:

```bash
security add-generic-password -s openskydrive.anthropic -a default -w
```

`scripts/osd` starts the app the way Finder would, so it does not pass your shell's environment
on. To use an exported `ANTHROPIC_API_KEY`, run the binary directly:
`target/OpenSkyDrive.app/Contents/MacOS/openskydrive start`. Permissions then belong to your
terminal. For an OpenAI model the names are `openskydrive.openai` and `OPENAI_API_KEY`.
</details>

<details>
<summary><b>Driving it by hand, without a model</b></summary>

The command language can be run directly, which is how the input and drawing code is tested:

```bash
printf 'move 400,300\nrect 380,280,420,320 green\n' | scripts/osd run
scripts/osd run --no-input < drawing.txt        # draw only, never touch input
scripts/osd inspect                             # frontmost app's interface as text
scripts/osd capture /tmp/screen.jpg             # one picture, as the model sees it
```
</details>

## The bar

It sits at the top of the main display, in the row of the menu bar, around the camera if there is
one. Drag it aside when it covers something; it stays there after the next start too, and comes back
to the middle when you leave it near there.

| | What it does |
|---|---|
| **The wing** | Shows what the assistant is doing: a ring closing in while it listens to you, a circling dot while it thinks, a sweeping arc while it looks for something on the screen, waves leaving its tail while it speaks. Click it to write instead of speaking: Return sends, Escape closes the field |
| **The microphone** | Turns it off and on. While it is off, the assistant hears nothing and takes what you write |
| **The gear** | Opens the settings |
| **The cross** | Closes the app |
| **The square** | Stops what is being said and done. It is there while there is something to stop |

Below them the bar shows what it heard, then what it does, then the words of the reply. A task of
several steps has a line of its own with its goal, the step it is on and how long it has run.

The bar is in no picture that the model gets, and the assistant's own clicks go through it to what is
below. On a second display there is none.

## Settings

The gear opens them, as do **Settings…** in the menu `◉ OSD`, opening the app a second time, and
asking for them. Every choice counts at once and is kept.

| | |
|---|---|
| **Voice** | One of ten, five of women and five of men. **Listen** says a sentence in it |
| **Answer in** | The language you speak, or always the same one |
| **Replies** | Spoken aloud, or only written in the bar |
| **Model** | Who answers, see [below](#who-answers), and an estimate of what it has cost since the start |
| **Ask before clicks that pay, buy, send or delete** | Such a click waits until you allow it. Off at first |
| **Show the assistant's own cursor** | The wing then also flies to where it acts, with a ring where it clicks. Off at first |
| **Lessons on the board** | Whether it teaches on the board by itself, offers to, or only does when you ask |
| **Names it should know** | Your projects, people and products, one in a line |
| **Memory and phone** | What it remembers, see [Memory](#memory), and whether [your phone](#from-your-phone) may in |

The voice, the language, written or spoken replies and the lessons also change when you ask: "говори
чоловічим голосом", "answer in English", "answer in text". The rest is yours alone: the assistant
cannot click or type in its own windows.

**Names.** Speech recognition writes a name from another language down by ear, so `work` comes out as
"ворк". The app compares such words by their sound with the names of your apps, of the folders in
your home folder, three levels deep, and of what you wrote down in the settings. (Desktop, Documents
and the like are not looked into for this; files there are found by a search when you ask for one.) It
tells the model what may have been meant, and only that: the list itself stays on the Mac. What has a
name nowhere on the Mac, such as a client or a colleague, belongs in **Names it should know**.

## Who answers

Hearing, voice and memory are the app's own and stay as they are. The model that thinks is chosen in
the settings, or under **Brain** in the menu:

| | Claude | GPT, with an API key | GPT, with your ChatGPT plan |
|---|---|---|---|
| **Models** | Haiku 5.5 | GPT-6.1 Terra and GPT-6.2 Sol. `--model openai/NAME` takes any other | Those your plan has, such as GPT-6 Luna and GPT-6.1 Terra |
| **What it needs** | Your Anthropic API key | Your OpenAI API key | Your plan. **Continue with ChatGPT** opens your browser, where you allow it |
| **What it costs** | A little for each answer. The settings add it up, and `scripts/osd logs` has it for each request | The same, at higher prices: a token costs up to 10 times as much with Terra as with Haiku, and up to 20 times with Sol | Nothing more. It counts toward the limits of the plan |

The model you choose gets ready while the one before goes on, and then takes over the conversation
and the task. It also answers after the next start. **Manage Usage** opens ChatGPT's settings,
which show how much of the plan OpenSkyDrive has used and let you cap it.

When the plan is used up, the app says so and lets you go on with Claude. The task waits until
then, and what you asked last is not lost. It never changes the model, or what is paid with, by
itself.

## Memory

One conversation that lasts all day would grow slower and dearer with every request, and still
lose things. So the conversations with the model stay short, and what matters is kept apart from
them, in one file on your Mac, in three layers:

| Layer | What is in it | How long |
|---|---|---|
| **Journal** | What you asked, what it answered and opened, and which window was in front, each with its time | Half a year |
| **Session** | What was done in one stretch of work, a line for each thing, with its page or file. A pause of four hours ends a session | Until you delete it |
| **Facts** | The little that matters later too: decisions, names, habits | While it is true; at most 40 |

The app itself writes the journal, as things happen, so it holds what happened and not what a
model recalls. In quiet minutes the model reads what is new in it, writes down what was done, and
puts the facts in order: what is no longer true or no longer matters is dropped, all the more when
a session is over. Each conversation begins with the facts and with what was done in this session.
Anything older is looked up in the journal before it is answered.

"Remember that ..." and "forget that ..." change the facts at once. **Memory** in the menu shows
what is remembered, stops it from being written, and forgets everything. Password managers and
private browser windows are never written down. [SECURITY.md](SECURITY.md) has the details.

## From your phone

You see the Mac's screens live, zoom in with two fingers, and write what to do. Dictation works
there as anywhere on the phone, and replies come in writing. With the pointer button on you tap,
drag and scroll yourself, and with the keyboard button what you write goes straight to the Mac,
not to the model: that is the way to enter a password.

1. Install [Tailscale](https://tailscale.com) on the Mac and on the phone, with the same account.
   It is a private network of your own devices, encrypted between them, so nothing is open to the
   internet.
2. Choose **Phone Remote => Let My Phone In** in the menu bar, and point the phone's camera at the
   code. Add the page to the home screen to have it at hand.

The way in is open while the app runs, and the Mac and its displays then stay awake; leave the lid
open. While you use the phone, the Mac does not listen to its microphone. Any key or click at the
Mac brings it back. **New Link** makes the old link useless, for example when a phone was lost.

## Command language

Coordinates are pixels in the picture of the display in use, origin at the top left.

| Command | Meaning |
|---|---|
| `move X,Y [SPEED]`, `move +DX,-DY` | Move the pointer; SPEED in screen points per second |
| `click [right\|middle] [double\|triple] [X,Y]` | Click |
| `drag X1,Y1 X2,Y2 ...` | Press, move through the points, release |
| `scroll DY[,DX]` | Scroll at the pointer; positive DY scrolls down |
| `text TEXT` | Type the rest of the line exactly |
| `press KEY [KEY ...] [xN]` | Press a key or shortcut, e.g. `press cmd+shift+z`; several keys are pressed in order and `xN` repeats them, e.g. `press down left x10` |
| `hold KEY\|BUTTON`, `release` | Hold a key or button; release everything |
| `hotkey NAME` | A system shortcut, e.g. `spotlight`, `mission_control` |
| `open APP NAME` | Bring an app to the front, starting it if needed |
| `open https://ADDRESS`, `open /PATH` | Open a web page, a document or a folder; nothing that macOS would run or install |
| `window left\|right\|maximize\|minimize\|close` | Arrange the frontmost window |
| `window center [WIDTHxHEIGHT]` | Put it in the middle of the screen, as large as it is or in percent of the screen, e.g. `window center 60x75` |
| `window fullscreen [off]` | Give it the whole screen, without the menu bar, or take it back |
| `on display N`, `window display N` | Use the positions of display N from here on; move the frontmost window to it |
| `sleep [MS]` | Wait |
| `zoom X,Y` | Get an enlarged picture of the area around a point |
| `click [right\|middle] [double\|triple] on DESCRIPTION`, `move on DESCRIPTION`, `drag on FIRST; SECOND` | Aim at something described in words; a vision model finds it and the command runs there, in the same call |
| `find DESCRIPTION` | Ask a vision model for the position of something, as numbers |
| `read`, then `press #N`, `fill #N TEXT`, `pick #N OPTION` | The front window as text with numbered controls, and acting on them |
| `wait until still\|changed`, `wait for "TEXT"` | Wait for the screen instead of for a fixed time |
| `inspect` | Get the frontmost app's interface as text |
| `rect`, `circle`, `line`, `polyline`, `arc`, `label` | Draw; options `[COLOR] [fill C] [width N] [id NAME]` |
| `clear [ID]` | Remove drawings |
| `stop` | Stop the batch |

## Troubleshooting

| Symptom | Try |
|---|---|
| System Settings has no list called Accessibility | macOS 27.2 calls it **Device Control and Data Access**. The dialogs and `scripts/osd doctor` use the name that your macOS shows. **System Audio Recording Only** is another list, which the app does not need |
| `doctor` says a permission is missing after you granted it | Quit and reopen the terminal; if you rebuilt with an ad hoc signature, grant it again |
| The assistant interrupts itself | `scripts/osd audio-check`; lower the volume, use headphones, or pass `--no-echo-cancellation` |
| "no Anthropic API key" or "no OpenAI API key" | Write it into `.env`, or open the app and paste it (or `scripts/osd setup`), or choose another model there |
| The ChatGPT plan is used up, though ChatGPT itself still works | The part of it that OpenSkyDrive may use is capped: **Brain => Manage Usage** |
| "Getting ready to hear you" stays for long | At the first start and after its own updates macOS prepares the models, which takes a minute or two. When that happens at every start, the disk is nearly full and macOS throws the result away: free some space |
| It hears the wrong words | `scripts/osd logs` shows what it heard; a closer or better microphone helps most |
| It does not know a name | Write it into **Names it should know** in the settings. `scripts/osd names "WHAT IT HEARD"` shows what a phrase is taken for |
| It answers in the wrong language | **Answer in** in the settings holds it to one |
| The bar covers a menu | Drag it aside |
| The phone says the Mac cannot be reached | Is the Mac awake, OpenSkyDrive running and Tailscale connected on both? **Phone Remote => Show Link** says what is wrong |
| It clicks slightly off target | Ask it to zoom first, or try `--picture-width 1600` |
| Something went wrong and you want to see why | `scripts/osd logs` |
