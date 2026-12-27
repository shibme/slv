export const all = <T extends HTMLElement = HTMLElement>(selector: string, inside: ParentNode = document): T[] => [...inside.querySelectorAll<T>(selector)];

export const one = <T extends HTMLElement = HTMLElement>(selector: string, inside: ParentNode = document): T => {
  const element = inside.querySelector<T>(selector);
  if (!element) throw new Error(`There is no ${selector}`);
  return element;
};

/** True if somebody prefers a page that keeps still. */
export const calm = matchMedia('(prefers-reduced-motion: reduce)');

/** Marks one of several buttons as chosen. */
export const press = (buttons: Iterable<Element>, chosen: Element): void => {
  for (const button of buttons) button.setAttribute('aria-pressed', String(button === chosen));
};

/** Plays an animation of the style sheet again. */
export const replay = (element: Element, name: string): void => {
  element.classList.remove(name);
  void (element as HTMLElement).offsetWidth;
  element.classList.add(name);
};

/** Sends a wave through the wall of letters on the start page, from the middle of an element. */
export const wave = (kind: 'open' | 'locked' | 'add', from: Element): void => {
  const { left, top, width, height } = from.getBoundingClientRect();
  document.dispatchEvent(new CustomEvent('slv-wave', { detail: { x: left + width / 2, y: top + height / 2, kind } }));
};

/** Runs something once for each frame at most, however often it is asked for. */
export const eachFrame = (draw: () => void): (() => void) => {
  let waiting = false;
  return () => {
    if (waiting) return;
    waiting = true;
    requestAnimationFrame(() => {
      waiting = false;
      draw();
    });
  };
};

/** Says when an element comes into view, and when it leaves. */
export const watchView = (element: Element, changed: (visible: boolean) => void, rootMargin = '0px'): void =>
  new IntersectionObserver((entries) => changed(entries.at(-1)?.isIntersecting ?? false), { rootMargin }).observe(element);

/** Lets the marker of a row slide to what is chosen in it. The first time, it is simply there. */
export function slide(row: HTMLElement): void {
  const chosen = row.querySelector<HTMLElement>(':is([aria-current], [aria-selected=true])');
  const appears = chosen && row.style.getPropertyValue('--on') !== '1';
  row.classList.toggle('still', Boolean(appears));
  if (chosen) {
    row.style.setProperty('--x', `${chosen.offsetLeft}px`);
    row.style.setProperty('--w', `${chosen.offsetWidth}px`);
  }
  if (appears) void row.offsetWidth;
  row.classList.remove('still');
  row.style.setProperty('--on', chosen ? '1' : '0');
}

/** Scrolls a row sideways, so that an item is in its middle. The page itself stays where it is. */
export function center(row: HTMLElement, item: HTMLElement): void {
  if (row.scrollWidth > row.clientWidth) row.scrollTo({ left: item.offsetLeft - (row.clientWidth - item.offsetWidth) / 2, behavior: calm.matches ? 'instant' : 'smooth' });
}
