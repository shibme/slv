"""Draws the picture that chats and social networks show next to a link.

The logo, the colors and the typeface come from the website. Run it again when one
of them changes, after `npm install`:

    python3 -m pip install playwright==1.66.1 pillow
    python3 -m playwright install chromium
    python3 website/data/card.py

In a chat, the picture is only a few centimeters wide. So there is little on it, and
all of that is large.
"""

import base64
import io
import subprocess
from pathlib import Path

from PIL import Image
from playwright.sync_api import sync_playwright

WEBSITE = Path(__file__).resolve().parent.parent
CARD = WEBSITE / "static/img/slv-social-card.jpg"
TYPEFACE = WEBSITE / "node_modules/@fontsource-variable/mona-sans/files/mona-sans-latin-wght-normal.woff2"
WIDTH, HEIGHT = 1200, 630

# Names that every project could have. The letters behind them only look encrypted.
SECRETS = {
    "DATABASE_URL": "H5T5B3LBC77RORTYYNP3LP",
    "SESSION_KEY": "JF3UM7PFI5SPFNFAWYERX4",
    "API_KEY": "NKLG3GVWOIQKDMOY3YHVSC",
}

STYLES = """
body {
  /* These two have the same letters, so the picture doesn't depend on the computer. */
  --mono: Menlo, 'DejaVu Sans Mono', monospace;
  background:
    radial-gradient(560px 480px at 968px 236px, rgb(196 72 98 / 0.55), rgb(140 46 68 / 0.24) 50%, transparent 78%),
    linear-gradient(160deg, #171c20, var(--bg) 55%);
}
.command, .added, .logo, h1 { position: absolute; white-space: pre; }
.command { left: 72px; top: 100px; display: flex; font: 700 42.5px/1.2 var(--mono); letter-spacing: -0.04em; }
.command span { color: var(--ruby); }
b { width: 47px; color: var(--open); font-weight: 700; }
.added { inset: 219px 0 auto; border-block: 1px solid rgb(127 220 177 / 0.2); mask: linear-gradient(90deg, #000 56%, transparent 77%); }
.added p { display: flex; align-items: center; height: 61px; padding-left: 72px; background: rgb(127 220 177 / 0.12); font: 500 29.5px/1 var(--mono); }
.added p + p { border-top: 1px solid rgb(127 220 177 / 0.08); }
/* Lighter than on the website, because it gets so small */
.added span { color: #d99fae; }
.logo { left: 800px; top: 62px; width: 330px; height: auto; overflow: visible; filter: drop-shadow(0 34px 40px rgb(0 0 0 / 0.75)); }
h1 { left: 67px; top: 474px; font: 700 84px/0.98 Mona; letter-spacing: -0.045em; }
em {
  display: inline-block; margin-bottom: -0.18em; padding: 0 0.06em 0.18em 0; font-style: normal;
  background: linear-gradient(98deg, var(--ruby-a), var(--ruby-b) 92%); background-clip: text; color: transparent;
}
"""


def logo() -> str:
    """The same drawing as on the pages"""
    code = "import { logo } from './src/icons.ts'; console.log(logo('card').value);"
    node = ["node", "--input-type=module", "--eval", code]
    return subprocess.run(node, cwd=WEBSITE, check=True, stdout=subprocess.PIPE, text=True).stdout


def markup() -> str:
    typeface = base64.b64encode(TYPEFACE.read_bytes()).decode()
    colors = (WEBSITE / "src/styles/base.css").read_text()
    added = "".join(f"<p><b>+</b>{name}: <span>SLV_VSS_AFLGWL75{letters}</span></p>" for name, letters in SECRETS.items())
    return f"""<!doctype html><html lang="en" data-theme="dark"><meta charset="utf-8"><title>SLV</title>
<style>@font-face {{ font-family: Mona; src: url(data:font/woff2;base64,{typeface}); font-weight: 200 900; }}
{colors}{STYLES}</style>
<div class="command"><b>$</b>git commit -m <span>"Add secrets"</span></div>
<div class="added">{added}</div>
{logo()}
<h1>Commit your secrets. <em>Safely.</em></h1>"""


def main() -> None:
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch()
        # Twice as large as it will be, because the edges get smoother that way
        page = browser.new_page(viewport={"width": WIDTH, "height": HEIGHT}, device_scale_factor=2)
        page.set_content(markup())
        page.wait_for_function("document.fonts.check('700 84px Mona')")
        large = Image.open(io.BytesIO(page.screenshot()))
        browser.close()
    # JPEG normally saves less color than light, and then ruby on black gets blurred
    large.convert("RGB").resize((WIDTH, HEIGHT), Image.Resampling.LANCZOS).save(CARD, quality=88, subsampling=0, optimize=True)
    print(f"{CARD.relative_to(WEBSITE)}: {CARD.stat().st_size // 1024} KB")


if __name__ == "__main__":
    main()
