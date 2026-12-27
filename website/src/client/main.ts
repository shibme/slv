import { copy } from './copy.ts';
import { all, calm, eachFrame, one, slide, wave } from './dom.ts';
import { decrypt, scramble } from './scramble.ts';
import { setUpTabs } from './tabs.ts';

const root = document.documentElement;

/** Interactive pieces. Their code is loaded shortly before somebody gets to them. */
const PIECES: Record<string, () => Promise<{ default: (element: HTMLElement) => void }>> = {
  '[data-widget=access]': () => import('./access.ts'),
  '[data-widget=keys]': () => import('./keys.ts'),
  '[data-widget=quantum]': () => import('./quantum.ts'),
  '[data-widget=tui]': () => import('./tui.ts'),
  '[data-widget=composer]': () => import('./composer.ts'),
  '[data-field]': () => import('./field.ts'),
  '[data-story]': () => import('./story.ts'),
  '[data-swap]': () => import('./swap.ts'),
};
const near = new IntersectionObserver(
  (entries) => {
    for (const { isIntersecting, target } of entries) {
      if (!isIntersecting) continue;
      near.unobserve(target);
      for (const [selector, load] of Object.entries(PIECES)) if (target.matches(selector)) void load().then((piece) => piece.default(target as HTMLElement));
    }
  },
  { rootMargin: '600px' },
);
for (const element of all(Object.keys(PIECES).join())) near.observe(element);

setUpTabs();

/* The contents are part of the header of the documentation, so they are needed right away. */
const docs = document.querySelector<HTMLElement>('.docs-body');
if (docs) void import('./contents.ts').then((piece) => piece.default(docs));

/* Rows with a marker. It moves along when the row gets another size, or when the font arrives. */
const resized = new ResizeObserver((entries) => {
  for (const { target } of entries) slide(target as HTMLElement);
});
for (const row of all('[data-slide]')) resized.observe(row);
void document.fonts.ready.then(() => all('[data-slide]').forEach(slide));

/* On the start page, the links at the top say which part is on the screen. */
const parts = all<HTMLAnchorElement>('.top nav[aria-label=Main] a').filter(({ hash, pathname }) => hash && pathname === location.pathname && document.getElementById(hash.slice(1)));
if (parts.length) {
  const middle = new IntersectionObserver(
    (entries) => {
      const section = entries.findLast(({ isIntersecting }) => isIntersecting)?.target;
      if (!section) return;
      for (const link of parts) {
        if (link.hash === `#${section.id}`) link.setAttribute('aria-current', 'location');
        else link.removeAttribute('aria-current');
      }
      slide(parts[0]!.parentElement!);
    },
    { rootMargin: '-40% 0px -59% 0px' },
  );
  for (const section of all('main > section')) middle.observe(section);
}

/* Light and dark. Without a choice, the site follows the system. */
const prefersDark = matchMedia('(prefers-color-scheme: dark)');
const isDark = (): boolean => (root.dataset.theme ? root.dataset.theme === 'dark' : prefersDark.matches);

function switchTheme(button: HTMLElement): void {
  const theme = isDark() ? 'light' : 'dark';
  try {
    if ((theme === 'dark') === prefersDark.matches) localStorage.removeItem('slv-theme');
    else localStorage.setItem('slv-theme', theme);
  } catch {
    // Some browsers don't let pages remember anything. The choice is good for this page then.
  }
  const apply = (): void => void (root.dataset.theme = theme);
  if (!document.startViewTransition || calm.matches) {
    apply();
    return;
  }
  const { left, top, width, height } = button.getBoundingClientRect();
  const [x, y] = [left + width / 2, top + height / 2];
  root.style.setProperty('--reveal-x', `${x}px`);
  root.style.setProperty('--reveal-y', `${y}px`);
  root.style.setProperty('--reveal-r', `${Math.hypot(Math.max(x, innerWidth - x), Math.max(y, innerHeight - y))}px`);
  root.classList.add('switching');
  const change = document.startViewTransition(apply);
  // If somebody presses the button again, the next change replaces this one.
  change.ready.catch(() => undefined);
  void change.finished.finally(() => root.classList.remove('switching'));
}

const openSearch = async (address: string): Promise<void> => (await import('./palette.ts')).openPalette(address);

document.addEventListener('click', ({ target }) => {
  const button = (target as Element).closest<HTMLElement>('button');
  if (!button) return;
  if (button.matches('.copy')) void copy(button, one('code', button.parentElement!).textContent ?? '');
  if (button.dataset.copy) void copy(button, button.dataset.copy);
  if (button.dataset.search) void openSearch(button.dataset.search);
  if ('themeSwitch' in button.dataset) switchTheme(button);
  if ('print' in button.dataset) print();
});
document.addEventListener('keydown', (event) => {
  const typing = (event.target as Element).matches('input, select, textarea, [data-widget=tui] *');
  if ((event.key === '/' && !typing && !event.ctrlKey && !event.metaKey) || (event.key === 'k' && (event.ctrlKey || event.metaKey))) {
    event.preventDefault();
    void openSearch(one('[data-search]').dataset.search!);
  }
});

/* A light that follows the pointer along the edges of cards */
const spots = all('.spot');
if (spots.length && matchMedia('(hover: hover)').matches) {
  const pointer = { x: 0, y: 0 };
  const shine = eachFrame(() => {
    for (const spot of spots) {
      const { left, top, right, bottom } = spot.getBoundingClientRect();
      if (pointer.x < left - 260 || pointer.x > right + 260 || pointer.y < top - 260 || pointer.y > bottom + 260) continue;
      spot.style.setProperty('--px', `${pointer.x - left}px`);
      spot.style.setProperty('--py', `${pointer.y - top}px`);
    }
  });
  document.addEventListener(
    'pointermove',
    ({ clientX, clientY }) => {
      Object.assign(pointer, { x: clientX, y: clientY });
      shine();
    },
    { passive: true },
  );
}

/* The large logo turns a little towards the pointer. */
for (const emblem of calm.matches ? [] : all('[data-shine]')) {
  const section = emblem.closest<HTMLElement>('section')!;
  section.addEventListener(
    'pointermove',
    ({ clientX, clientY }) => {
      const { left, top, width, height } = emblem.getBoundingClientRect();
      const [x, y] = [(clientX - left - width / 2) / innerWidth, (clientY - top - height / 2) / innerHeight];
      one('div', emblem).style.transform = `perspective(700px) rotateY(${x * 46}deg) rotateX(${-Math.min(y, 0.7) * 34}deg)`;
    },
    { passive: true },
  );
  if (!section.matches('.hero')) continue;
  // When its two ribbons meet, the wall behind them feels it. A click plays that again.
  const meet = (): void => void setTimeout(() => wave('open', emblem), 640);
  meet();
  emblem.addEventListener('click', () => {
    for (const animation of emblem.getAnimations({ subtree: true })) animation.play();
    meet();
  });
}

for (const element of all('[data-decrypt]')) decrypt(element);
for (const element of all('[data-reveal]')) setTimeout(() => scramble(element, element.dataset.reveal!, 1500), 700);
