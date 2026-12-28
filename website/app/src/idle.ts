/** SLV ends the connection when nobody uses it. The page tells SLV when somebody does, and the user when it is about to end. */

import { html } from '../../src/html.ts';
import { icon } from '../../src/icons.ts';
import { make, when } from './dom.ts';
import { ask } from './session.ts';

const WARN = 60;
const REPORT = 20_000;

let deadline = Infinity;
let reported = 0;
let banner: HTMLElement | undefined;
let clock = 0;

export function setTimeLeft(seconds: number): void {
  deadline = Date.now() + seconds * 1000;
  show();
}

const minutes = (seconds: number): string => `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}`;

function show(): void {
  const left = Math.max(0, Math.round((deadline - Date.now()) / 1000));
  if (left > WARN) {
    banner?.remove();
    banner = undefined;
    return;
  }
  banner ??= make(html`<div class="idle-banner" role="alertdialog" aria-label="The session ends soon">${icon('clock')}<p>Nobody has used SLV for a while. The session ends in <strong></strong></p><button type="button" class="button" data-do="stay">Stay connected</button></div>`);
  if (!banner.isConnected) (document.querySelector('dialog[open]') ?? document.body).append(banner);
  banner.querySelector('strong')!.textContent = minutes(left);
}

async function stay(): Promise<void> {
  reported = Date.now();
  const { left } = await ask<{ left: number }>('active');
  setTimeLeft(left);
}

/** Moving the mouse and typing count as use, but only while there is a lot of time. At the end, somebody has to say so. */
export function watchUse(): void {
  const used = (): void => {
    if (banner || Date.now() - reported < REPORT) return;
    stay().catch(() => undefined);
  };
  for (const name of ['pointerdown', 'pointermove', 'keydown', 'wheel']) addEventListener(name, used, { passive: true });
  clock = window.setInterval(show, 1000);
}

export function stopWatching(): void {
  clearInterval(clock);
  deadline = Infinity;
  banner?.remove();
  banner = undefined;
}

when({ stay });
