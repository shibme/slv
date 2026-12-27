import { all, calm, eachFrame, one, watchView } from './dom.ts';

const between = (value: number, low: number, high: number): number => Math.min(high, Math.max(low, value));

/** With enough room, the story stays on the screen and scrolling tells it. Otherwise it is a normal list. */
export default function story(section: HTMLElement): void {
  const roomy = matchMedia('(min-width: 1001px) and (min-height: 700px)');
  const pin = one('.story-pin', section);
  const stage = one('[data-stage]', section);
  const stops = all('[data-go]', section);
  const steps = all('[data-step]', section);
  const lines = all('.stage-line', stage);
  const last = stops.length - 1;
  const room = (): number => section.offsetHeight - pin.offsetHeight;

  function show(now: number): void {
    if (stage.dataset.now === String(now)) return;
    stage.dataset.now = String(now);
    for (const element of steps) element.classList.toggle('now', Number(element.dataset.step) === now);
    for (const line of lines) {
      line.classList.toggle('in', Number(line.dataset.from) <= now);
      line.classList.toggle('mark', line.dataset.marks!.split(' ').includes(String(now)));
    }
    stops.forEach((stop, index) => {
      if (index + 1 === now) stop.setAttribute('aria-current', 'step');
      else stop.removeAttribute('aria-current');
    });
  }

  const move = eachFrame(() => {
    if (!roomy.matches) return;
    const done = between((pin.getBoundingClientRect().top - section.getBoundingClientRect().top) / room(), 0, 1) * last;
    // The file rests at each stop, and moves on halfway to the next one.
    const stop = Math.floor(done);
    const way = between((done - stop - 0.3) / 0.4, 0, 1);
    section.style.setProperty('--p', String((stop + way * way * (3 - 2 * way)) / last));
    section.style.setProperty('--all', String(done / last));
    show(Math.round(done) + 1);
  });

  for (const stop of stops) {
    stop.addEventListener('click', () => {
      const top = section.getBoundingClientRect().top + scrollY - parseFloat(getComputedStyle(pin).top);
      scrollTo({ top: top + ((Number(stop.dataset.go) - 1) / last) * room(), behavior: calm.matches ? 'instant' : 'smooth' });
    });
  }
  watchView(section, (visible) => {
    if (visible) addEventListener('scroll', move, { passive: true });
    else removeEventListener('scroll', move);
    move();
  });
  addEventListener('resize', move);
  move();
}
