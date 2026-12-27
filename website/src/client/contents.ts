import { slug } from '../slug.ts';
import { copy } from './copy.ts';
import { all, calm, center, eachFrame, one, slide } from './dom.ts';
import { openTabAround } from './tabs.ts';

/** Shows where the reader is: in the bar at the top, in the contents, and in the list of what is in this part. */
export default function contents(body: HTMLElement): void {
  const root = document.documentElement;
  const side = one('.contents-side', body);
  const list = one('.contents', side);
  const rail = one('[data-rail]', body);
  const bar = one('.bar-groups');
  const current = one('[data-current]');
  const headings = all('.prose :is(h2, h3, h4)', body);
  const links = new Map(all<HTMLAnchorElement>('.contents > ol a', side).map((link) => [link.hash.slice(1), link]));
  const parts = all('.contents > ol > li', side);
  let shown: HTMLElement | null | undefined;
  let part: HTMLElement | null = null;
  /** Where a link has led to. That counts until somebody moves on. */
  let wanted: HTMLElement | null = null;
  let arrived = false;

  /** The heading that the reader has passed last. There is none above the first part. */
  function find(): HTMLElement | null {
    if (wanted) {
      const { top, bottom } = wanted.getBoundingClientRect();
      const visible = bottom > 0 && top < innerHeight;
      if (visible || !arrived) {
        arrived ||= visible;
        return wanted;
      }
      wanted = null;
    }
    // Towards the end, the line moves down with the reader. Otherwise nobody would ever get to the last headings.
    const line = Math.max(innerHeight * 0.28, innerHeight * 0.95 - (root.scrollHeight - scrollY - innerHeight));
    let [low, high] = [0, headings.length];
    while (low < high) {
      const middle = (low + high) >> 1;
      if (headings[middle]!.getBoundingClientRect().top <= line) low = middle + 1;
      else high = middle;
    }
    return headings[low - 1] ?? null;
  }

  /** Moves the mark at the side of a list to one of its links. */
  function mark(box: HTMLElement, link: HTMLElement | null | undefined): void {
    for (const other of all('[aria-current]', box)) other.removeAttribute('aria-current');
    link?.setAttribute('aria-current', 'location');
    box.style.setProperty('--mark-top', `${link ? link.offsetTop + 4 : 0}px`);
    box.style.setProperty('--mark-height', `${link ? link.offsetHeight - 8 : 0}px`);
  }

  /** Scrolls a list so that a link in it can be seen. */
  function reveal(box: HTMLElement, link: HTMLElement): void {
    const [{ top, bottom }, frame] = [link.getBoundingClientRect(), box.getBoundingClientRect()];
    if (top < frame.top + 60 || bottom > frame.bottom - 60) box.scrollBy({ top: top - frame.top - frame.height * 0.4, behavior: calm.matches ? 'instant' : 'smooth' });
  }

  function openPart(next: HTMLElement | null): void {
    part = next;
    const id = part && one('h2', part).id;
    const position = parts.findIndex((item) => id && item.contains(links.get(id)!));
    parts.forEach((item, index) => {
      item.classList.toggle('now', index === position);
      item.classList.toggle('read', index < position);
    });
    const group = all('[data-parts]', bar).find(({ dataset }) => id && dataset.parts!.split(' ').includes(id));
    for (const link of all('[aria-current]', bar)) link.removeAttribute('aria-current');
    group?.setAttribute('aria-current', 'location');
    slide(bar);
    if (group) center(bar, group);
    current.textContent = id ? `${position + 1}. ${links.get(id)!.lastChild!.textContent}` : 'Contents';
    rail.hidden = !part;
    if (!part) return;
    one('ol', rail).replaceChildren(
      ...all(':is(h3, h4)', part).map((heading) => {
        const [item, link] = [document.createElement('li'), document.createElement('a')];
        item.className = heading.localName;
        link.href = `#${heading.id}`;
        link.textContent = heading.textContent;
        item.append(link);
        return item;
      }),
    );
    rail.scrollTop = 0;
  }

  function update(): void {
    root.classList.toggle('stuck', scrollY > 64);
    const heading = find();
    if (heading === shown) return;
    shown = heading;
    const next = heading?.closest<HTMLElement>('.part') ?? null;
    if (next !== part || !heading) openPart(next);
    if (!heading) return;
    const topic = heading.closest('.topic')?.querySelector('h3')?.id;
    const link = links.get(topic ?? one('h2', part!).id)!;
    const fold = parts.find((item) => item.contains(link))!.querySelector<HTMLElement>('.fold > ol');
    if (fold) mark(fold, topic ? link : null);
    reveal(list, link);
    const place = rail.querySelector<HTMLElement>(`a[href="#${CSS.escape(heading.id)}"]`);
    mark(one('ol', rail), place);
    if (place) reveal(rail, place);
  }
  const updateSoon = eachFrame(update);
  addEventListener('scroll', updateSoon, { passive: true });
  addEventListener('resize', updateSoon);

  /* Links to a heading, also to one inside of a tab that is closed */
  const target = (hash: string): HTMLElement | null => (hash.length > 1 ? document.getElementById(decodeURIComponent(hash.slice(1))) : null);
  function follow(hash: string): void {
    const element = target(hash);
    if (element) openTabAround(element);
    wanted = element && headings.includes(element) ? element : null;
    arrived = false;
    update();
  }
  addEventListener('hashchange', () => follow(location.hash));
  document.addEventListener('click', (event) => {
    const link = (event.target as Element).closest<HTMLAnchorElement>('a[href^="#"]');
    if (!link) return;
    follow(link.hash);
    if (link.matches('.anchor')) void copy(link, link.href);
  });
  // As soon as somebody scrolls, it counts what is on the screen.
  for (const name of ['wheel', 'touchmove', 'keydown']) addEventListener(name, () => (wanted = null), { passive: true });
  follow(location.hash);

  /* On phones, the contents open below the bar. */
  const toggle = one('[data-contents]');
  const open = (visible: boolean): void => {
    side.classList.toggle('open', visible);
    toggle.setAttribute('aria-expanded', String(visible));
    root.style.overflow = visible ? 'hidden' : '';
    if (visible) (side.querySelector<HTMLElement>('.now > a') ?? one('a', side)).focus({ preventScroll: true });
  };
  toggle.addEventListener('click', () => open(!side.classList.contains('open')));
  side.addEventListener('click', ({ target: element }) => {
    if ((element as Element).closest('a, [data-search]')) open(false);
  });
  addEventListener('keydown', ({ key }) => {
    if (key !== 'Escape' || !side.classList.contains('open')) return;
    open(false);
    toggle.focus();
  });

  /* A part as Markdown, for notes, for a chat or for an agent */
  const copyPart = one('[data-markdown]', rail);
  let source: Promise<string> | undefined;
  const markdown = async (id: string): Promise<string> => {
    source ??= fetch(copyPart.dataset.markdown!).then((response) => response.text());
    const lines = (await source).split('\n');
    const start = lines.findIndex((line) => line.startsWith('## ') && slug(line.slice(3)) === id);
    const end = lines.findIndex((line, index) => index > start && line.startsWith('## '));
    return `${lines.slice(start, end < 0 ? undefined : end).join('\n').trim()}\n`;
  };
  copyPart.addEventListener('click', () => part && void copy(copyPart, markdown(one('h2', part).id)));

  const filter = one('[data-filter]', body);
  const input = one<HTMLInputElement>('input', filter);
  const count = one('output', filter);
  const commands = filter.closest<HTMLElement>('.part')!;
  const topics = all('.topic', commands);
  const entries = all(':is(.entry, .topic:not(:has(.entry)) tbody tr)', commands);
  filter.hidden = false;
  input.addEventListener('input', () => {
    const words = input.value.toLowerCase().split(/\s+/).filter(Boolean);
    commands.classList.toggle('filtering', words.length > 0);
    const matches = (element: Element): boolean => words.every((word) => element.textContent!.toLowerCase().includes(word));
    let found = 0;
    for (const entry of entries) {
      const fits = matches(entry);
      found += Number(fits);
      entry.classList.toggle('no-match', !fits);
    }
    for (const topic of topics) topic.classList.toggle('no-match', !topic.querySelector(':is(.entry, tbody tr):not(.no-match)') && !matches(topic));
    count.textContent = words.length ? (found ? `${found} found` : 'Nothing found') : '';
    if (words.length) filter.scrollIntoView({ block: 'start', behavior: 'instant' });
  });
}
