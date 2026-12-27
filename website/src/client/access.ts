import { randomLetter, scramble } from './scramble.ts';
import { all, calm, one, press, replay, watchView, wave } from './dom.ts';

const NAMES: Record<string, [name: string, their: string]> = {
  person: ['This person', 'their'],
  pipeline: ['The pipeline', 'its'],
  cluster: ['The cluster', 'its'],
};
/** What happens by itself until somebody takes over, and for how long each scene stays. */
const SCENES = ['person', 'add', 'pipeline', 'cluster', 'stranger'];
const TURN = 4300;
const EXAMPLE = 'correct-horse-battery';

/** Lets people add secrets, open the vault as somebody, and choose who can read it. */
export default function access(figure: HTMLElement): void {
  const stage = one('.demo-stage', figure);
  const form = one<HTMLFormElement>('.demo-add', figure);
  const input = one<HTMLInputElement>('input', form);
  const file = one('.demo-file', figure);
  const lock = one('.demo-lock', figure);
  const caption = one('[data-caption]', figure);
  const pause = figure.querySelector<HTMLElement>('[data-pause]');
  const visitors = all('[data-who]', figure);
  const readers = all('[data-reader]', figure);
  const stored = all('dd', one('.demo-rows', file));
  const seen = all('.demo-read dd', figure);
  const [place, view] = [stored.at(-1)!, seen.at(-1)!];
  const empty = [place.textContent!, view.textContent!];
  let who = 'person';
  let timers: number[] = [];

  const later = (action: () => void, delay: number): void => void timers.push(window.setTimeout(action, delay));
  const isReader = (id: string): boolean => readers.some(({ dataset, ariaPressed }) => dataset.reader === id && ariaPressed === 'true');
  const seal = (): string => `SLV_VSS_AFLGWL75${Array.from({ length: 14 }, randomLetter).join('')}`;
  const added = (): boolean => !place.parentElement!.classList.contains('ghost');

  function show(message?: string): void {
    const open = isReader(who);
    const [name = '', their = ''] = NAMES[who] ?? [];
    figure.classList.toggle('open', open);
    press(visitors, visitors.find(({ dataset }) => dataset.who === who)!);
    replay(figure, 'turning');
    seen.forEach((value, index) => {
      if (value !== view || added()) later(() => scramble(value, open ? value.dataset.plain! : value.dataset.cipher!), calm.matches ? 0 : 260 + index * 90);
    });
    later(() => wave(open ? 'open' : 'locked', lock), 240);
    caption.textContent =
      message ??
      (open
        ? `${name} is a reader of the vault, so ${their} key opens it.`
        : who === 'stranger'
          ? 'Whoever gets a copy of the file sees names, but no values. Without the key of a reader, it stays locked.'
          : `${name} is not a reader any more, and ${their} key doesn’t open this vault.`);
  }

  /** The typed text moves into the file. On its way it turns into something that nobody can read. */
  function add(text: string): void {
    const sealed = seal();
    const [from, to, base] = [input, place, stage].map((element) => element.getBoundingClientRect()) as [DOMRect, DOMRect, DOMRect];
    Object.assign(place.dataset, { plain: text, cipher: sealed });
    Object.assign(view.dataset, { plain: text, cipher: sealed });
    input.value = '';
    replay(file, 'receives');
    wave('add', place);
    const arrive = (): void => {
      for (const value of [place, view]) {
        value.parentElement!.classList.remove('ghost');
        replay(value.parentElement!, 'fresh');
      }
      place.textContent = sealed;
      view.textContent = sealed;
      if (isReader(who)) later(() => scramble(view, text), 420);
    };
    if (calm.matches || !to.width) {
      arrive();
      return;
    }
    const letter = document.createElement('span');
    letter.className = 'demo-flying';
    letter.textContent = text;
    stage.append(letter);
    const [x, y] = [to.left - base.left, to.top - base.top + to.height / 2];
    letter.animate([{ translate: `${from.left - base.left + 12}px calc(${from.top - base.top + from.height / 2}px - 50%)` }, { translate: `${x}px calc(${y}px - 50%)` }], { duration: 720, easing: 'cubic-bezier(0.5, 0, 0.2, 1)', fill: 'forwards' });
    scramble(letter, sealed, 720);
    setTimeout(() => {
      letter.remove();
      arrive();
    }, 740);
  }

  function clear(): void {
    [place, view].forEach((value, index) => {
      value.parentElement!.classList.add('ghost');
      value.parentElement!.classList.remove('fresh');
      value.textContent = empty[index]!;
    });
  }

  function nudge(): void {
    replay(figure, 'nudge');
  }

  /* As long as nobody touches it, the demo plays by itself. */
  let scene = 0;
  let playing = 'autoplay' in figure.dataset && !calm.matches;

  function stopTimers(): void {
    timers.forEach(clearTimeout);
    timers = [];
  }
  function next(): void {
    scene = (scene + 1) % SCENES.length;
    const name = SCENES[scene]!;
    if (name === 'add') {
      [...EXAMPLE].forEach((_, index) => later(() => (input.value = EXAMPLE.slice(0, index + 1)), index * 36));
      later(() => {
        add(EXAMPLE);
        caption.textContent = 'Anyone can add a secret. The key for that is in the file, and it can’t read anything.';
      }, EXAMPLE.length * 36 + 500);
    } else {
      if (scene === 0) clear();
      who = name;
      show();
    }
    later(next, TURN);
  }
  function stop(): void {
    if (!playing) return;
    playing = false;
    stopTimers();
    figure.classList.remove('playing');
    caption.setAttribute('aria-live', 'polite');
    if (pause) pause.hidden = true;
    if (!added()) input.value = '';
  }
  if (playing) {
    figure.style.setProperty('--turn', `${TURN}ms`);
    if (pause) pause.hidden = false;
    pause?.addEventListener('click', stop);
    // It waits until somebody can see it. Below the first screen, only its upper edge shows at first.
    const inSight = '-34% 0px -24% 0px';
    watchView(
      figure,
      (visible) => {
        if (!playing) return;
        stopTimers();
        figure.classList.toggle('playing', visible);
        if (visible) later(next, TURN);
      },
      inSight,
    );
  } else {
    caption.setAttribute('aria-live', 'polite');
  }

  figure.addEventListener('click', ({ target }) => {
    const { who: visitor, reader, example } = (target as Element).closest<HTMLElement>('button')?.dataset ?? {};
    if (!visitor && !reader && !example) return;
    stop();
    if (example) {
      input.value = example;
      form.requestSubmit();
    }
    if (visitor) {
      who = visitor;
      show();
      if (!isReader(who)) nudge();
    }
    if (reader) {
      const button = readers.find(({ dataset }) => dataset.reader === reader)!;
      const joins = button.ariaPressed !== 'true';
      const [name = '', their = ''] = NAMES[reader]!;
      if (!joins && readers.filter(({ ariaPressed }) => ariaPressed === 'true').length === 1) {
        caption.textContent = 'SLV refuses to remove the last reader, because nobody could open the vault any more.';
        nudge();
        return;
      }
      button.ariaPressed = String(joins);
      if (joins) {
        show(`${name} is a reader now. The key of the vault was encrypted for ${their === 'its' ? 'it' : 'them'}. The values in the file didn’t change.`);
        return;
      }
      stored.forEach((value, index) => {
        if (value === place && !added()) return;
        value.dataset.cipher = seen[index]!.dataset.cipher = seal();
        scramble(value, value.dataset.cipher);
      });
      show(`${name} has lost access. The vault has a new key, and every value was encrypted again.`);
    }
  });
  form.addEventListener('focusin', stop);
  form.addEventListener('submit', (event) => {
    event.preventDefault();
    stop();
    const text = input.value.trim();
    if (!text) {
      input.focus();
      return;
    }
    add(text);
    caption.textContent = isReader(who)
      ? 'Encrypted with the key for writing, and added to the file. Readers can see it.'
      : 'You have added a secret that you can’t read. Adding takes no key, reading does.';
  });
}
