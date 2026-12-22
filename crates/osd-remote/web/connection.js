// Talking to the Mac. The key comes with the link and goes along with every request.

const KEPT_KEY = "key";
// The Mac says something at least every ten seconds; after this silence the line is dead.
const LONGEST_SILENCE = 25_000;

const givenKey = location.hash.slice(1);
if (givenKey) {
  localStorage.setItem(KEPT_KEY, givenKey);
}
const key = givenKey || localStorage.getItem(KEPT_KEY) || "";

export class WrongKey extends Error {}
export class NoConnection extends Error {}

export async function call(address, { body, signal } = {}) {
  const headers = { Authorization: `Bearer ${key}` };
  const request = { headers, signal, cache: "no-store" };
  if (body !== undefined) {
    request.method = "POST";
    request.body = JSON.stringify(body);
    headers["Content-Type"] = "application/json";
  }
  const response = await fetch(address, request).catch((error) => {
    throw signal?.aborted ? error : new NoConnection();
  });
  if (response.status === 401) {
    throw new WrongKey();
  }
  if (!response.ok) {
    throw new Error(await response.text());
  }
  return response;
}

// Everything the Mac tells, until the connection ends.
export async function* news(signal) {
  const silence = new AbortController();
  const inTime = async (answer) => {
    const timer = setTimeout(() => silence.abort(), LONGEST_SILENCE);
    try {
      return await answer;
    } finally {
      clearTimeout(timer);
    }
  };
  const response = await inTime(
    call("/api/news", { signal: AbortSignal.any([signal, silence.signal]) }),
  );
  const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
  let rest = "";
  for (;;) {
    const { done, value } = await inTime(reader.read());
    if (done) {
      return;
    }
    const lines = (rest + value).split("\n");
    rest = lines.pop();
    for (const line of lines) {
      yield JSON.parse(line);
    }
  }
}

// Does things on the Mac one after another, in the order they were asked for.
let last = Promise.resolve();

export function act(what) {
  const done = last.then(() => call("/api/act", { body: what }));
  last = done.catch(() => {});
  return done;
}
