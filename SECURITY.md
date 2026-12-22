# Security

OpenSkyDrive lets a language model see your screen and use your mouse and keyboard. Read
this before running it on a machine that matters.

## What leaves your Mac

While a session runs, the app sends to the company whose model answers, Anthropic for Claude and
OpenAI for a model of your ChatGPT plan:

- what you say, as text. The sound of your microphone is turned into words on the Mac and never
  leaves it,
- pictures of your displays, with each request of yours and after each batch of actions,
- the text of the front window when the model asks for it (`read`, `inspect`) or plans a lesson,
- names and places on your Mac: which app, folder or name from the settings something you said sounds
  like, never the whole list; and, when the model looks for a file (`find_files`), the paths that
  were found or what is in the folder it asked about. What is in the files is not sent,
- from the memory: the facts and what was done in this session, at the start of each
  conversation; what the model looks up in the journal; and, in quiet minutes after you used the
  assistant, what is new in the journal, for the model to go through. That includes the titles
  and addresses of the windows that were in front.

OpenAI is asked with every request not to store it.

With an OpenAI Realtime model (`--model gpt-realtime-2.1`) the sound of your microphone goes to
OpenAI too, and pictures go also when you start speaking and whenever a screen changes by
itself (checked every 3 seconds; `--watch-seconds 0` turns that off). One more picture goes to a
second model there each time the model aims at something it describes (`click on`, `move on`,
`drag on`) or uses `find`, which is most clicks (`--locator-model`; an empty name turns this off).
The memory is then only a journal, which goes there as far as the model looks things up in it.

When the app first starts, it fetches the models that hear and speak from Hugging Face and
compares each file with a checksum that is part of the app. With `--update-check` it asks GitHub at
each start whether the original project has a newer release. These requests carry no key, no
picture and nothing about you or the session; like any request, they show the service your
network address.

Nothing is sent anywhere else.

## What stays on your Mac

- **The log** of each session, in `~/Library/Logs/OpenSkyDrive` (the newest 30). It holds what was
  said and which commands ran. Text the model typed is recorded only as a length, but what you say
  is recorded as it was recognised, so anything you dictate is in the log. `--no-log` turns the
  log off. Pictures and audio are not stored.
- **The memory**, in `~/Library/Application Support/OpenSkyDrive/memory.sqlite`, a file only your
  account can read. The journal in it holds what you asked, what the assistant answered and opened,
  and the titles and addresses of the windows that were in front, for half a year. Lines about what
  was done and the facts stay until you delete them. Left out are password managers and other
  protected apps, windows whose titles say that they are private, the parts of an address that look
  like keys, and what follows a word such as "password" in a request. A password said without such
  a word is not recognised as one. **Memory** in the menu shows what is remembered, stops the
  writing and forgets everything; `--no-memory` starts without it.
- **Your choices**, such as the voice and the names you wrote down in the settings, in small files in
  `~/Library/Application Support/OpenSkyDrive` that only your account can read.
- **Your API key**, in the `.env` file you wrote it into, or in the keychain.
- **Your sign-in to ChatGPT**, if you use your plan, in
  `~/Library/Application Support/OpenSkyDrive/chatgpt.json`, a file only your account can read. It
  lets the app ask the models of your plan and see the address of your account, not your chats.
  **Sign Out of ChatGPT** in the menu ends it on the Mac and at OpenAI. While you sign in, the app
  waits on `127.0.0.1` for your browser to come back, and takes nothing but the answer to its own
  question.

## The way in from the phone

Phone Remote is off until you turn it on in the menu. Then:

- The app answers only on the Mac itself (`127.0.0.1`, port 47590), and Tailscale passes that on
  inside your own Tailscale network, encrypted from device to device. It is reachable neither from
  the internet nor from the network the Mac is in.
- Every request has to carry the key from the link, 256 random bits. It stands behind the `#`,
  which browsers do not send, so it is in no log. **Whoever has the link and is in your Tailscale
  network sees your screens and controls your Mac as you do.** Keep it like a password; New Link in
  the menu makes the old one useless.
- What you do there yourself, clicks and text typed straight to the Mac, passes neither the model
  nor a log. What you write as a request does, as if you had said it.
- The phone shows everything that is on the screen, password managers included.
- The Mac stays awake and unlocked while Phone Remote is on, so anyone beside it can use it.

## What the model can do

Anything you can do with a mouse and keyboard. The guards that exist:

- Commands are refused while a password manager, Keychain Access or a system password prompt
  is frontmost, and those apps' windows are left out of every picture.
- Speaking, pressing Escape twice, pressing any key or moving the mouse stops the running
  batch and releases every held key and button.
- The model has no shell or network tool of its own. The only one for files, `find_files`, gives
  their names and places, not what is in them. The one command that starts a
  program, `open`, only accepts the plain name of an app in the system's or your own
  Applications folders. That still includes Terminal. It also opens web pages, folders and
  documents, but no file that macOS would run or install.
- **Ask before clicks that pay, buy, send or delete** in the settings makes such clicks, and the keys
  that do the same, wait until you allow them. It is off at first; without it the model is only told
  to ask you.
- Commands are refused while a window of the app itself is in front, so the model cannot change that
  choice or any other. It can only change the voice, the language, written or spoken replies and the
  lessons, by tools made for that, and close the app.
- Every result tells the model which app is frontmost, and it is instructed not to type
  until the app it means is in front.

These guards reduce accidents. They are **not a sandbox**. The model can still reach your
files, a terminal and the network through the apps on your screen. Text on your screen (a web
page, an email, a document) can instruct the model, and it may follow it. Do not leave a
session running unattended, and do not run one while sensitive material is visible. Away from
the Mac, watch its screen on the phone while it works.

## Known limits

- A click can land on a protected app's window that is visible behind another app.
- The model can type into the wrong app if the frontmost app changes between its looking
  and its typing.
- A key pasted into the app is stored by the app itself, so the keychain asks you before
  another program reads it. A key you add with the `security` tool can be read with that tool
  by any process running as you.
- An app built without a code-signing identity carries an ad hoc signature. macOS then asks for
  the permissions and for keychain access again after each build, because the signature changes.
- The identity that `scripts/signing-identity.sh` makes keeps the permissions across builds. Any
  process running as you can sign with it, and a program signed that way gets the permissions you
  gave the app. Keychain access is still asked for after each build.
- The titles and pages in the journal were written by others. The model is told never to take them
  for instructions, but that is no guarantee.

## Reporting a vulnerability

Please do not open a public issue for a security problem. Use GitHub's private vulnerability
reporting on this repository ("Security" tab, "Report a vulnerability"). Include steps to
reproduce and the macOS version.
