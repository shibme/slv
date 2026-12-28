import { calm } from './dom.ts';

const pick = (letters: string): string => letters[Math.floor(Math.random() * letters.length)]!;
export const randomLetter = (): string => pick('ABCDEFGHIJKLMNOPQRSTUVWXYZ234567');
/** For headlines. Together, these are about as wide as the letters of a normal word. */
const smallLetter = (): string => pick('aacefijklrstvyz7');

const running = new WeakMap<HTMLElement, number>();

/** Shows a text at once, also while the element still dissolves into another one. */
export function settle(element: HTMLElement, text: string): void {
  cancelAnimationFrame(running.get(element) ?? 0);
  element.textContent = text;
}

/** Lets a text dissolve into another one, letter by letter, the way encrypted values look. */
export function scramble(element: HTMLElement, text: string, duration = 620, letter = randomLetter): void {
  const before = element.textContent ?? '';
  // Nothing moves while the page is hidden.
  if (calm.matches || document.hidden || before === text) {
    settle(element, text);
    return;
  }
  cancelAnimationFrame(running.get(element) ?? 0);
  const start = performance.now();
  let drawn = 0;
  const draw = (now: number): void => {
    const progress = Math.min(1, (now - start) / duration);
    if (now - drawn > 32 || progress === 1) {
      drawn = now;
      const settled = Math.floor(progress * text.length);
      const length = Math.round(before.length + (text.length - before.length) * progress);
      element.textContent = text.slice(0, settled) + Array.from({ length: Math.max(0, length - settled) }, letter).join('');
    }
    if (progress < 1) running.set(element, requestAnimationFrame(draw));
    else element.textContent = text;
  };
  running.set(element, requestAnimationFrame(draw));
}

/** Lets a word in a headline appear out of nonsense, without moving what is around it. */
export function decrypt(element: HTMLElement): void {
  if (calm.matches) return;
  const text = element.textContent!;
  Object.assign(element.style, { width: `${element.offsetWidth}px`, whiteSpace: 'nowrap' });
  element.textContent = Array.from(text, smallLetter).join('');
  setTimeout(() => scramble(element, text, 1100, smallLetter), 350);
  setTimeout(() => element.removeAttribute('style'), 1700);
}
