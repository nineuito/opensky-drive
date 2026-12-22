// The wing that flies to the Mac's screen when a request leaves.

const FLIGHT_TIME = 640;
const WING_WIDTH = 34;

const centre = (element) => {
  const { left, top, width, height } = element.getBoundingClientRect();
  return { x: left + width / 2 - WING_WIDTH / 2, y: top + height / 2 - WING_WIDTH / 2 };
};

export function fly(from, to) {
  if (matchMedia("(prefers-reduced-motion: reduce)").matches) {
    return;
  }
  const [start, end] = [centre(from), centre(to)];
  const wing = document.querySelector("#sign svg").cloneNode(true);
  wing.classList.add("flying");
  document.body.append(wing);
  const at = ({ x, y }, scale) => `translate(${x}px, ${y}px) scale(${scale})`;
  const flight = wing.animate(
    [
      { transform: at(start, 1), opacity: 1 },
      { transform: at(end, 0.6), opacity: 1, offset: 0.8 },
      { transform: at(end, 0.4), opacity: 0 },
    ],
    { duration: FLIGHT_TIME, easing: "cubic-bezier(0.22, 1, 0.36, 1)" },
  );
  flight.finished.finally(() => wing.remove());
}
