Optional local files: `base-poster.jpg` and `favicon.ico`. These are excluded
from Git alongside the other game artwork. The working copy uses a clean,
high-quality screenshot of this client's base and the owner's favicon. A clean
BYOA build falls back to the original IPA artwork/icon. Linked worktrees use
the main checkout’s branding for each file missing from their own branding directory.

With a [disposable test API and web proxy](../../docs/pvp.md#local-testing) running, capture the test account’s base:

```sh
WARZONE_CAPTURE_BACKGROUND=1 WARZONE_WIDE=1 node web/tests/browser_smoke.mjs
python3 -B tools/build/build.py --web-shell-only
```

The check signs in as the disposable Telegram fixture, hides interface layers,
and captures a 3840×2160 JPEG directly from the renderer. It
restores the test viewport afterwards. The normal smoke check does not overwrite
artwork. Loading artwork, layout, buttons and fonts always come from the IPA.
