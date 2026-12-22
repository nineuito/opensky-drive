// What the page says, in the language of the phone.

const ENGLISH = {
  screen: "The Mac's screen",
  displays: "Displays",
  hands: "Control the Mac myself",
  handsHint: "Tap to click. Hold for the right button. Drag to scroll, hold and drag to move things. Two fingers zoom and move the picture.",
  full: "Full screen",
  request: "What should I do?",
  send: "Send",
  typing: "Type on the Mac",
  type: "Type it",
  hide: "Hide what I type",
  stop: "Stop",
  empty: "Write or dictate what to do. You will see it being done on the screen above.",
  lost: "The Mac cannot be reached. It must be awake, with OpenSkyDrive running. Trying again.",
  notSent: "This did not reach the Mac. Try once more.",
  wrongKey: "This link no longer opens the Mac. Take a new one there: the OpenSkyDrive menu, Phone Remote.",
  states: {
    starting: "Starting",
    idle: "Ready",
    listening: "Listening",
    thinking: "Thinking",
    speaking: "Answering",
    acting: "Working",
    asleep: "Asleep",
    lost: "Offline",
  },
};

const UKRAINIAN = {
  screen: "Екран Mac",
  displays: "Екрани",
  hands: "Керувати самому",
  handsHint: "Торкнись, щоб клікнути. Утримуй для правої кнопки. Веди, щоб гортати, утримуй і веди, щоб перетягнути. Два пальці збільшують і рухають картинку.",
  full: "На весь екран",
  request: "Що зробити?",
  send: "Надіслати",
  typing: "Друкую на Mac",
  type: "Надрукувати",
  hide: "Сховати те, що друкую",
  stop: "Стоп",
  empty: "Напиши або надиктуй, що зробити. На екрані вгорі буде видно, як це робиться.",
  lost: "Немає зв'язку з Mac. Він має не спати, а OpenSkyDrive - працювати. Пробую ще.",
  notSent: "Це не дійшло до Mac. Спробуй ще раз.",
  wrongKey: "Це посилання вже не відкриває Mac. Візьми нове там: меню OpenSkyDrive, Phone Remote.",
  states: {
    starting: "Запускаюсь",
    idle: "На зв'язку",
    listening: "Слухаю",
    thinking: "Думаю",
    speaking: "Відповідаю",
    acting: "Виконую",
    asleep: "Сплю",
    lost: "Немає зв'язку",
  },
};

const isUkrainian = navigator.language.startsWith("uk");

export const language = isUkrainian ? "uk" : "en";
export const words = isUkrainian ? UKRAINIAN : ENGLISH;
