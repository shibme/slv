import { html, raw, type Html } from './html.ts';

/** Line icons on a grid of 24 by 24. */
const PATHS = {
  arrow: '<path d="M5 12h14M13 6l6 6-6 6"/>',
  atom: '<circle cx="12" cy="12" r="1.4"/><ellipse cx="12" cy="12" rx="9.5" ry="3.9"/><ellipse cx="12" cy="12" rx="9.5" ry="3.9" transform="rotate(60 12 12)"/><ellipse cx="12" cy="12" rx="9.5" ry="3.9" transform="rotate(120 12 12)"/>',
  book: '<path d="M5 4.5A1.5 1.5 0 0 1 6.5 3H19v18H6.5A1.5 1.5 0 0 1 5 19.5z"/><path d="M5 18.5A1.5 1.5 0 0 1 6.5 17H19M9 7.5h6M9 11h4"/>',
  branch: '<circle cx="6.5" cy="5.5" r="2.5"/><circle cx="6.5" cy="18.5" r="2.5"/><circle cx="17.5" cy="8.5" r="2.5"/><path d="M6.5 8v8M17.5 11c0 3.5-4 3.7-7 4.5"/>',
  check: '<path d="m5 12.5 4.5 4.5L19 7.5"/>',
  chevron: '<path d="m6 9.5 6 6 6-6"/>',
  chip: '<rect x="6" y="6" width="12" height="12" rx="2"/><path d="M10 10h4v4h-4zM9 3v3M15 3v3M9 18v3M15 18v3M3 9h3M3 15h3M18 9h3M18 15h3"/>',
  close: '<path d="m6 6 12 12M18 6 6 18"/>',
  cloud: '<path d="M7 18.5a4.5 4.5 0 0 1-.6-8.96 6 6 0 0 1 11.5 1.5A3.8 3.8 0 0 1 17.5 18.5z"/>',
  clock: '<circle cx="12" cy="12" r="8.5"/><path d="M12 7v5.2l3.4 2"/>',
  code: '<path d="m8.5 7-5 5 5 5M15.5 7l5 5-5 5"/>',
  container: '<path d="M3 8.5 12 4l9 4.5v7L12 20l-9-4.5zM7.5 10.7v5M12 11.5V20M16.5 10.7v5M3 8.5l9 3 9-3"/>',
  copy: '<rect x="8.5" y="8.5" width="12" height="12" rx="2"/><path d="M15.5 8.5v-3a2 2 0 0 0-2-2h-8a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h3"/>',
  cube: '<path d="m12 3 8 4.5v9L12 21l-8-4.5v-9zM4 7.5l8 4.5 8-4.5M12 12v9"/>',
  dice: '<rect x="4" y="4" width="16" height="16" rx="3.5"/><path stroke-width="2.7" d="M8.5 8.5h.01M15.5 8.5h.01M12 12h.01M8.5 15.5h.01M15.5 15.5h.01"/>',
  dots: '<path stroke-width="2.8" d="M5.5 12h.01M12 12h.01M18.5 12h.01"/>',
  download: '<path d="M12 4v11M7 10.5l5 5 5-5M4.5 20h15"/>',
  exit: '<path d="M14 4.5H6v15h8M10.5 12H21M17.5 8.5 21 12l-3.5 3.5"/>',
  eye: '<path d="M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12z"/><circle cx="12" cy="12" r="2.8"/>',
  file: '<path d="M6 3h8l5 5v13H6zM14 3v5h5"/><path d="M10 13.5v-1a2 2 0 0 1 4 0v1M9.3 13.5h5.4v4H9.3z"/>',
  folder: '<path d="M3.5 6.5a1.5 1.5 0 0 1 1.5-1.5h4.2l2.3 2.5H19a1.5 1.5 0 0 1 1.5 1.5v9a1.5 1.5 0 0 1-1.5 1.5H5a1.5 1.5 0 0 1-1.5-1.5z"/>',
  gear: '<path d="M4 7h9M17 7h3M4 17h3M11 17h9"/><circle cx="15" cy="7" r="2"/><circle cx="9" cy="17" r="2"/>',
  help: '<circle cx="12" cy="12" r="8.8"/><path d="M9.4 9.3a2.7 2.7 0 1 1 3.9 2.6c-.9.5-1.3 1-1.3 2M12 16.8h.01"/>',
  history: '<path d="M3.5 12A8.5 8.5 0 1 0 6.4 5.6L3.8 8.2M3.6 3.8v4.5h4.5M12 7.4V12l3.2 1.9"/>',
  hide: '<path d="M4 4l16 16M9.9 5.8A9 9 0 0 1 12 5.5c6 0 9.5 6.5 9.5 6.5a17 17 0 0 1-3 3.7M6.2 7.6A17 17 0 0 0 2.5 12s3.5 6.5 9.5 6.5a9 9 0 0 0 4.2-1M10 10a2.8 2.8 0 0 0 4 4"/>',
  idea: '<path d="M9 17.5c0-2.5-3-3.8-3-7.5a6 6 0 0 1 12 0c0 3.7-3 5-3 7.5zM9.5 21h5"/>',
  key: '<circle cx="8" cy="15.5" r="4.5"/><path d="m11.3 12.3 8.2-8.3M16 7.5l3 3M13.5 10l2 2"/>',
  laptop: '<rect x="4.5" y="5" width="15" height="10.5" rx="1.5"/><path d="M2.5 19h19"/>',
  link: '<path d="M10 14a4 4 0 0 0 5.7 0l3.2-3.2a4 4 0 0 0-5.7-5.7L12 6.3M14 10a4 4 0 0 0-5.7 0l-3.2 3.2a4 4 0 0 0 5.7 5.7l1.2-1.2"/>',
  list: '<path d="M9 6h11M9 12h11M9 18h11M4 6h.01M4 12h.01M4 18h.01"/>',
  lock: '<path class="shackle" d="M8 11V7.5a4 4 0 0 1 8 0V11"/><rect x="5" y="11" width="14" height="9.5" rx="2"/><path d="M12 14.5v2.5"/>',
  moon: '<path d="M20 14.5A8.5 8.5 0 0 1 9.5 4a8.5 8.5 0 1 0 10.5 10.5z"/>',
  pause: '<path d="M8.5 5.5v13M15.5 5.5v13"/>',
  pencil: '<path d="m4 20 .8-4L16 4.8a1.7 1.7 0 0 1 2.4 0l.8.8a1.7 1.7 0 0 1 0 2.4L8 19.2zM14 7l3 3"/>',
  person: '<circle cx="12" cy="8" r="4"/><path d="M4.5 20.5c.8-4 3.8-6 7.5-6s6.7 2 7.5 6"/>',
  people: '<circle cx="9" cy="8.5" r="3.5"/><path d="M2.5 19.5c.6-3.5 3.2-5.2 6.5-5.2s5.9 1.7 6.5 5.2M15.5 5.3a3.5 3.5 0 0 1 0 6.4M17.5 14.7c2.2.6 3.6 2.2 4 4.8"/>',
  play: '<path d="M7 4.5v15l12-7.5z"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  print: '<path d="M7 9V3.5h10V9M7 17H4.5V9h15v8H17M7 14h10v6.5H7z"/>',
  refresh: '<path d="M19.5 8A8.3 8.3 0 0 0 4.2 9.6M4.5 16a8.3 8.3 0 0 0 15.3-1.6M20 3.5V8.4h-4.9M4 20.5v-4.9h4.9"/>',
  ring: '<circle cx="12" cy="12" r="8.5"/><circle cx="12" cy="12" r="4"/>',
  robot: '<rect x="4.5" y="8" width="15" height="11" rx="2.5"/><path d="M12 8V4.5M9 13v1.5M15 13v1.5M2 12.5v3M22 12.5v3"/><circle cx="12" cy="3.7" r=".8"/>',
  search: '<circle cx="10.5" cy="10.5" r="6.5"/><path d="m15.5 15.5 5 5"/>',
  server: '<rect x="3.5" y="4" width="17" height="6.5" rx="1.5"/><rect x="3.5" y="13.5" width="17" height="6.5" rx="1.5"/><path d="M7 7.25h.01M7 16.75h.01M11 7.25h6M11 16.75h6"/>',
  shield: '<path d="M12 3 4.5 6v5.5c0 4.6 3 8 7.5 9.5 4.5-1.5 7.5-4.9 7.5-9.5V6z"/><path d="m8.8 12 2.3 2.3 4.3-4.5"/>',
  sidebar: '<rect x="3.5" y="4.5" width="17" height="15" rx="2.5"/><path d="M9.5 4.5v15"/>',
  stranger: '<circle cx="12" cy="8" r="4"/><path d="M4.5 20.5c.8-4 3.8-6 7.5-6 1.5 0 2.9.3 4 1M17 17l4.5 4.5M21.5 17 17 21.5"/>',
  sun: '<circle cx="12" cy="12" r="4"/><path d="M12 2.5v2M12 19.5v2M2.5 12h2M19.5 12h2M5.3 5.3l1.4 1.4M17.3 17.3l1.4 1.4M5.3 18.7l1.4-1.4M17.3 6.7l1.4-1.4"/>',
  trash: '<path d="M4.5 6.5h15M9 6.5V4h6v2.5M6.5 6.5l.8 13.5h9.4l.8-13.5M10 10.5v6M14 10.5v6"/>',
  undo: '<path d="M8.5 4.5 4 9l4.5 4.5M4 9h10.2a5.3 5.3 0 0 1 0 10.6H9"/>',
  up: '<path d="M12 19V5M6 11l6-6 6 6"/>',
  upload: '<path d="M12 16V5M7 9.5l5-5 5 5M4.5 20h15"/>',
  terminal: '<rect x="3" y="4.5" width="18" height="15" rx="2"/><path d="m7 9.5 3 2.5-3 2.5M12.5 15H17"/>',
} as const;

export type IconName = keyof typeof PATHS;

export const isIcon = (name: string): name is IconName => name in PATHS;

export const icon = (name: IconName, className = ''): Html =>
  html`<svg class="icon${className && ` ${className}`}" viewBox="0 0 24 24" aria-hidden="true">${raw(PATHS[name])}</svg>`;

/** A lock whose shackle can swing open. */
export const lock = (): Html => icon('lock', 'lock');

export const github = (): Html =>
  html`<svg class="icon solid" viewBox="0 0 24 24" aria-hidden="true"><path d="M12 .3a12 12 0 0 0-3.8 23.4c.6.1.8-.3.8-.6v-2c-3.3.7-4-1.6-4-1.6-.6-1.4-1.4-1.8-1.4-1.8-1-.7.1-.7.1-.7 1.2.1 1.8 1.2 1.8 1.2 1.1 1.9 2.9 1.3 3.5 1 .1-.8.4-1.3.8-1.6-2.7-.3-5.5-1.3-5.5-5.9 0-1.3.5-2.4 1.2-3.2 0-.4-.5-1.6.2-3.2 0 0 1-.3 3.3 1.2a11.5 11.5 0 0 1 6 0c2.3-1.5 3.3-1.2 3.3-1.2.7 1.6.2 2.8.1 3.2.8.8 1.2 1.9 1.2 3.2 0 4.6-2.8 5.6-5.5 5.9.5.4.9 1 .9 2.2v3.3c0 .3.1.7.8.6A12 12 0 0 0 12 .3"/></svg>`;

/**
 * Two ribbons, one on top of the other. Each side of them is one shape, also where the other ribbon covers it, so that
 * they can move. The titanium is nearly black, so it gets lighter colors in the dark. Gradients need their own names,
 * because a page can show the logo more than once.
 */
export const logo = (id: string, className = ''): Html => html`<svg class="logo${className && ` ${className}`}" viewBox="0 0 128.67 134.71" aria-hidden="true"><defs><radialGradient id="${id}a"><stop stop-color="light-dark(#6b7478,#bbcbd2)"/><stop offset=".6" stop-color="light-dark(#4f5559,#8a959c)"/><stop offset="1" stop-color="light-dark(#2c3135,#4d565d)"/></radialGradient><radialGradient id="${id}b"><stop stop-color="#c45a6f"/><stop offset=".6" stop-color="#9d3a4f"/><stop offset="1" stop-color="#6e2736"/></radialGradient><radialGradient id="${id}c"><stop stop-color="light-dark(#4a5054,#828c93)"/><stop offset=".7" stop-color="light-dark(#2e3338,#505962)"/><stop offset="1" stop-color="light-dark(#1f2326,#363d42)"/></radialGradient><radialGradient id="${id}d"><stop stop-color="#b34b60"/><stop offset=".7" stop-color="#8c3143"/><stop offset="1" stop-color="#5f212e"/></radialGradient></defs><g class="ribbons"><g class="titanium"><path fill="url(#${id}c)" d="M41.05 15.15h87.62L41.05 119.58h87.62l-14.38 14.38H10.21L97.83 29.53H53.11z"/><path fill="url(#${id}a)" d="M79.06 29.53h18.77L10.21 133.96 0 123.75z"/></g><g class="ruby"><path fill="url(#${id}d)" d="M97.83 105.19H79.06L66.08 89.74l-9.38-11.19-9.39-11.19L0 10.98 10.21.77z"/><path fill="url(#${id}b)" d="M128.67 15.15H41.05l12.06 14.38 12.97 15.46 9.39 11.19 9.39 11.18 43.81 52.22H41.05l12.06-14.39h44.72L10.21.77h104.08z"/></g></g></svg>`;
