import type { Screens } from '../screens.ts';
import { one, replay } from './dom.ts';

const KEYS: Record<string, string> = { Enter: '\r', Tab: '\t', Escape: '\x1b', ArrowDown: 'j', ArrowUp: 'k' };
/** The program hides a secret when nobody has pressed a key for this long. */
const HIDES_AFTER = 10_000;

/** Real screens that follow the keys, exactly the way the program does. */
export default function tui(figure: HTMLElement): void {
  const screen = one('.screen', figure);
  let data: Omit<Screens, 'styles'> | undefined;
  let now = '';
  let hiding = 0;
  const loaded = fetch(figure.dataset.screens!)
    .then((response) => response.json() as Promise<Omit<Screens, 'styles'>>)
    .then((screens) => {
      data = screens;
      now = screens.first;
      follow();
    });

  /** A phone only shows a part of the screen. That has to be the one with what is chosen. */
  function follow(): void {
    screen.scrollLeft = 0;
    const start = screen.getBoundingClientRect().left;
    const places = [...screen.querySelectorAll(data!.chosen)].map((piece) => piece.getBoundingClientRect());
    const end = Math.max(...places.map((place) => place.right));
    if (end > start + screen.clientWidth) screen.scrollLeft = Math.min(...places.map((place) => place.left)) - start - 24;
  }

  function open(name: string): void {
    const { rows, screens, moves } = data!;
    now = name;
    screen.innerHTML = screens[name]!.map((row) => `<div>${rows[row]}</div>`).join('');
    follow();
    clearTimeout(hiding);
    const later = moves[name]?.wait;
    if (later) hiding = window.setTimeout(() => open(later), HIDES_AFTER);
  }

  function type(name: string): void {
    const button = figure.querySelector(`[data-key="${CSS.escape({ ArrowDown: 'j', ArrowUp: 'k' }[name] ?? name)}"]`);
    if (button) {
      button.classList.add('hit');
      setTimeout(() => button.classList.remove('hit'), 160);
    }
    const moves = data?.moves[now];
    const key = KEYS[name] ?? name;
    if (!moves || !(key in moves)) return;
    const next = moves[key];
    if (next && data!.screens[next]) open(next);
    else replay(screen, 'unknown');
  }

  screen.addEventListener('keydown', (event) => {
    if (event.ctrlKey || event.metaKey || event.altKey || (event.key === 'Tab' && event.shiftKey)) return;
    const name = event.key.length === 1 ? event.key.toLowerCase() : event.key;
    if (!(name in KEYS) && !/^[1-5hjklmx]$/.test(name)) return;
    event.preventDefault();
    type(name);
  });
  one('.tui-keys', figure).addEventListener('click', async ({ target }) => {
    const button = (target as Element).closest<HTMLElement>('[data-key]');
    if (!button) return;
    await loaded;
    type(button.dataset.key!);
  });
}
