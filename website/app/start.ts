import { html } from '../src/html.ts';
import { logo } from '../src/icons.ts';

/** The page before anything has happened. Everything else is made in the browser. */
export const startPage = (): string => html`<!doctype html>
<html lang="en" translate="no" data-page="app">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex">
<meta name="google" content="notranslate">
<title>SLV</title>
<meta name="theme-color" content="#f4f5f7" media="(prefers-color-scheme: light)">
<meta name="theme-color" content="#0b0d0f" media="(prefers-color-scheme: dark)">
<link rel="icon" href="/favicon.ico" sizes="32x32">
<link rel="icon" href="/slv.svg" type="image/svg+xml">
<link rel="preload" href="/mona-sans.woff2" as="font" type="font/woff2" crossorigin>
<link rel="stylesheet" href="/app.css">
<script src="/early.js"></script>
<script type="module" src="/app.js"></script>
</head>
<body>
<div class="gate" id="gate"><div class="gate-first"><div class="emblem"><div>${logo('gate')}</div></div></div></div>
<noscript><p class="without">This page needs JavaScript.</p></noscript>
</body>
</html>
`.value;
