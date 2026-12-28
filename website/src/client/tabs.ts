import { all, center, slide } from './dom.ts';

type System = 'mac' | 'windows' | 'linux';

function currentSystem(): System {
  const { userAgentData, platform } = navigator as Navigator & { userAgentData?: { platform: string } };
  const name = (userAgentData?.platform || platform || '').toLowerCase();
  return name.includes('mac') || name.includes('iphone') || name.includes('ipad') ? 'mac' : name.includes('win') ? 'windows' : 'linux';
}

/** The tab that fits to the computer of the reader. */
const PREFERRED: Record<System, string[]> = { mac: ['Homebrew', 'zsh'], windows: ['Windows', 'PowerShell'], linux: ['Linux and macOS', 'bash'] };

function select(tab: HTMLElement, focus = false): void {
  const list = tab.parentElement!;
  for (const item of all('[role=tab]', list)) {
    const chosen = item === tab;
    item.setAttribute('aria-selected', String(chosen));
    item.tabIndex = chosen ? 0 : -1;
    const panel = document.getElementById(item.getAttribute('aria-controls')!)!;
    panel.classList.toggle('shown', chosen);
    panel.classList.toggle('gone', !chosen);
  }
  slide(list);
  center(list, tab);
  if (focus) tab.focus({ preventScroll: true });
}

/** Arrow keys walk through a row of tabs, or through a column. */
export function walk(event: KeyboardEvent, tabs: HTMLElement[]): HTMLElement | undefined {
  const [back, on] = tabs[0]?.parentElement?.ariaOrientation === 'vertical' ? ['ArrowUp', 'ArrowDown'] : ['ArrowLeft', 'ArrowRight'];
  const index = tabs.indexOf(event.target as HTMLElement);
  const next = { [on!]: index + 1, [back!]: index - 1, Home: 0, End: -1 }[event.key];
  if (next === undefined || index < 0) return undefined;
  event.preventDefault();
  return tabs.at(next % tabs.length);
}

export function setUpTabs(inside: ParentNode = document): void {
  const preferred = PREFERRED[currentSystem()];
  for (const group of all('[data-tabs]', inside)) {
    const list = group.querySelector<HTMLElement>('[role=tablist]')!;
    const tabs = all('[role=tab]', list);
    list.addEventListener('click', ({ target }) => {
      const tab = (target as Element).closest<HTMLElement>('[role=tab]');
      if (tab) select(tab);
    });
    list.addEventListener('keydown', (event) => {
      const next = walk(event, tabs);
      if (next) select(next, true);
    });
    const fitting = tabs.find(({ textContent }) => preferred.includes(textContent?.trim() ?? ''));
    if (fitting && fitting !== tabs[0]) select(fitting);
  }
}

/** Opens the tab that contains an element, for links into it. */
export function openTabAround(element: Element): void {
  const panel = element.closest('.tab-panel');
  const tab = panel && document.getElementById(panel.getAttribute('aria-labelledby')!);
  if (tab) select(tab);
}
