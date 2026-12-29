import { copy } from './copy.ts';
import { all, calm, one, slide, wave } from './dom.ts';
import { decrypt, scramble } from './scramble.ts';
import { followPointer } from './spot.ts';
import { setUpTabs } from './tabs.ts';
import { switchTheme } from './theme.ts';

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

followPointer();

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
  // When its two ribbons meet, the wall behind them feels it. A click plays that again, also while it is still running.
  let meeting: ReturnType<typeof setTimeout> | undefined;
  const meet = (): void => {
    clearTimeout(meeting);
    meeting = setTimeout(() => wave('open', emblem), 640);
  };
  meet();
  emblem.addEventListener('click', () => {
    for (const animation of emblem.getAnimations({ subtree: true })) {
      // Not the transition that turns it towards the pointer
      if (!(animation instanceof CSSAnimation)) continue;
      animation.currentTime = 0;
      animation.play();
    }
    meet();
  });
}

for (const element of all('[data-decrypt]')) decrypt(element);
for (const element of all('[data-reveal]')) setTimeout(() => scramble(element, element.dataset.reveal!, 1500), 700);
