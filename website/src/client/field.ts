import { calm, watchView } from './dom.ts';
import { randomLetter } from './scramble.ts';

/** What the light makes readable. None of it is real. */
const TEXT = [
  'DATABASE_URL=postgres://shop:hunter2@db/shop',
  'only the right key can read this',
  'STRIPE_KEY=pay-4fQ2m9LkVx7T',
  'SESSION_KEY=b7e1f0c49ad25c3e',
  'secrets live next to your code',
  'SMTP_PASSWORD=correct-horse-battery-staple',
  'no server, no account, no network',
].join('   ');
const [WIDTH, HEIGHT, RADIUS] = [13, 25, 175];

interface Wave {
  x: number;
  y: number;
  kind: 'open' | 'locked' | 'add';
  start: number;
}
/** How far each wave gets, how fast, and whether it leaves readable letters. */
const WAVES = {
  open: { reach: 860, speed: 0.72, readable: true },
  add: { reach: 420, speed: 0.6, readable: false },
  locked: { reach: 240, speed: 0.5, readable: false },
};

/** A wall of encrypted letters. The pointer is a light that makes them readable, and so does a key that fits. */
export default function field(canvas: HTMLCanvasElement | HTMLElement): void {
  if (!(canvas instanceof HTMLCanvasElement)) return;
  const context = canvas.getContext('2d')!;
  const wall = document.createElement('canvas');
  const wallContext = wall.getContext('2d')!;
  const light = { x: 0, y: 0, toX: 0, toY: 0, power: 0 };
  let waves: Wave[] = [];
  let letters: string[] = [];
  let [columns, rows, scale, movedAt, frame, drawnAt, flippedAt] = [0, 0, 1, -9999, 0, 0, 0];
  let ink = '';
  let colors = { light: '', open: '', add: '', locked: '' };

  const font = `13px ${getComputedStyle(canvas).getPropertyValue('--mono')}`;
  const readableAt = (column: number, row: number): string => TEXT[(column + row * 37) % TEXT.length]!;

  function drawLetter(index: number): void {
    const [x, y] = [(index % columns) * WIDTH, Math.floor(index / columns) * HEIGHT];
    wallContext.clearRect(x, y, WIDTH, HEIGHT);
    wallContext.fillText(letters[index]!, x + 2, y + 17);
  }

  function resize(): void {
    const { clientWidth, clientHeight } = canvas;
    if (!clientWidth || !clientHeight) return;
    scale = Math.min(2, devicePixelRatio);
    for (const surface of [canvas as HTMLCanvasElement, wall]) {
      surface.width = clientWidth * scale;
      surface.height = clientHeight * scale;
      surface.getContext('2d')!.setTransform(scale, 0, 0, scale, 0, 0);
    }
    columns = Math.ceil(clientWidth / WIDTH);
    rows = Math.ceil(clientHeight / HEIGHT);
    letters = Array.from({ length: columns * rows }, randomLetter);
    paint();
  }

  function paint(): void {
    const dark = getComputedStyle(canvas).getPropertyValue('--dark').trim() === '1';
    ink = dark ? 'rgb(170 184 191 / 0.1)' : 'rgb(48 58 64 / 0.105)';
    colors = dark ? { light: '246 160 178', open: '127 220 177', add: '246 160 178', locked: '170 184 191' } : { light: '164 46 74', open: '11 107 71', add: '164 46 74', locked: '72 84 92' };
    wallContext.clearRect(0, 0, canvas.clientWidth, canvas.clientHeight);
    wallContext.font = context.font = font;
    wallContext.fillStyle = ink;
    letters.forEach((_, index) => drawLetter(index));
    draw(performance.now());
  }

  /** The rows of the wall between two heights that also lie between two others. */
  const rowsIn = (from: number, to: number, [top, bottom]: [number, number]): [number, number] => [Math.max(0, Math.floor(Math.max(from, top) / HEIGHT)), Math.min(rows, Math.min(to, bottom) / HEIGHT)];

  /** A ring of letters that light up while the wave passes. */
  function drawWave({ x, y, kind, start }: Wave, now: number, part: [number, number]): void {
    const { reach, speed, readable } = WAVES[kind];
    const radius = (now - start) * speed;
    const width = 60 + radius * 0.22;
    const fade = 1 - radius / (reach + width);
    const [first, end] = rowsIn(y - radius, y + radius, part);
    for (let row = first; row < end; row++) {
      for (let column = Math.max(0, Math.floor((x - radius) / WIDTH)); column < Math.min(columns, (x + radius) / WIDTH); column++) {
        const behind = (radius - Math.hypot(column * WIDTH + 6 - x, row * HEIGHT + 12 - y)) / width;
        if (behind < 0 || behind > 1) continue;
        context.clearRect(column * WIDTH, row * HEIGHT, WIDTH, HEIGHT);
        context.fillStyle = `rgb(${colors[kind]} / ${(1 - behind) * fade * 0.7})`;
        context.fillText(readable && behind > 0.08 ? readableAt(column, row) : letters[row * columns + column]!, column * WIDTH + 2, row * HEIGHT + 17);
      }
    }
  }

  /** The part of the wall that is on the screen, from top to bottom. */
  const inSight = (more = 0): [number, number] => {
    const { top, height } = canvas.getBoundingClientRect();
    return [Math.max(0, Math.floor(-top - more)), Math.min(height, Math.ceil(innerHeight - top + more))];
  };

  /** Draws what is on the screen, and a little more for those who scroll fast. A wall that keeps still is drawn once, so all of it. */
  function draw(now: number): void {
    const part = inSight(calm.matches ? Infinity : 260);
    const [top, bottom] = part;
    if (!letters.length || bottom <= top) return;
    context.save();
    context.beginPath();
    context.rect(0, top, canvas.clientWidth, bottom - top);
    context.clip();
    context.clearRect(0, top, canvas.clientWidth, bottom - top);
    context.drawImage(wall, 0, top * scale, wall.width, (bottom - top) * scale, 0, top, wall.width / scale, bottom - top);
    waves = waves.filter(({ kind, start }) => (now - start) * WAVES[kind].speed < WAVES[kind].reach);
    for (const wave of waves) drawWave(wave, now, part);
    if (light.power >= 0.02) drawLight(part);
    context.restore();
  }

  /** The letters around the pointer, which are readable. */
  function drawLight(part: [number, number]): void {
    const hole = context.createRadialGradient(light.x, light.y, 0, light.x, light.y, RADIUS);
    hole.addColorStop(0.35, `rgb(0 0 0 / ${light.power})`);
    hole.addColorStop(1, 'transparent');
    context.globalCompositeOperation = 'destination-out';
    context.fillStyle = hole;
    context.fillRect(light.x - RADIUS, light.y - RADIUS, 2 * RADIUS, 2 * RADIUS);
    context.globalCompositeOperation = 'source-over';
    const [first, end] = rowsIn(light.y - RADIUS, light.y + RADIUS, part);
    for (let row = first; row < end; row++) {
      for (let column = Math.max(0, Math.floor((light.x - RADIUS) / WIDTH)); column < Math.min(columns, (light.x + RADIUS) / WIDTH); column++) {
        const distance = Math.hypot(column * WIDTH + 6 - light.x, row * HEIGHT + 12 - light.y) / RADIUS;
        if (distance > 1) continue;
        const clear = distance < 0.62 || Math.random() > (distance - 0.62) * 2.4;
        context.fillStyle = `rgb(${colors.light} / ${(1 - distance) ** 1.25 * 0.62 * light.power})`;
        context.fillText(clear ? readableAt(column, row) : randomLetter(), column * WIDTH + 2, row * HEIGHT + 17);
      }
    }
  }

  function tick(now: number): void {
    frame = requestAnimationFrame(tick);
    const idle = now - movedAt > 2600;
    if (now - drawnAt < (idle && !waves.length ? 40 : 15)) return;
    drawnAt = now;
    if (idle) {
      const [top, bottom] = inSight();
      light.toX = canvas.clientWidth * (0.5 + 0.45 * Math.sin(now * 0.00021));
      light.toY = top + (bottom - top) * (0.5 + 0.42 * Math.sin(now * 0.00033 + 1.2));
    }
    const speed = idle ? 0.03 : 0.16;
    light.x += (light.toX - light.x) * speed;
    light.y += (light.toY - light.y) * speed;
    light.power += ((idle ? 0.5 : 1) - light.power) * 0.05;
    if (now - flippedAt > 90) {
      flippedAt = now;
      wallContext.fillStyle = ink;
      for (let count = 0; count < 5; count++) {
        const index = Math.floor(Math.random() * letters.length);
        letters[index] = randomLetter();
        drawLetter(index);
      }
    }
    draw(now);
  }

  new ResizeObserver(resize).observe(canvas);
  new MutationObserver(paint).observe(document.documentElement, { attributeFilter: ['data-theme'] });
  matchMedia('(prefers-color-scheme: dark)').addEventListener('change', paint);
  if (calm.matches) return;
  light.x = light.toX = canvas.clientWidth * 0.85;
  light.y = light.toY = innerHeight * 0.3;
  canvas.parentElement!.addEventListener(
    'pointermove',
    ({ clientX, clientY, pointerType }) => {
      if (pointerType === 'touch') return;
      const { left, top } = canvas.getBoundingClientRect();
      movedAt = performance.now();
      light.toX = clientX - left;
      light.toY = clientY - top;
    },
    { passive: true },
  );
  document.addEventListener('slv-wave', (event) => {
    const { x, y, kind } = (event as CustomEvent<Omit<Wave, 'start'>>).detail;
    const { left, top } = canvas.getBoundingClientRect();
    waves = [...waves.slice(-2), { x: x - left, y: y - top, kind, start: performance.now() }];
  });
  watchView(canvas, (visible) => {
    cancelAnimationFrame(frame);
    if (visible) frame = requestAnimationFrame(tick);
  });
}
