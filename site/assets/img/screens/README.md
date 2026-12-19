# Real screenshot slots

The hero uses a real capture: `rigel-desktop.png` (1280 x 800), copied from `docs/assets/rigel-desktop.png` in https://github.com/Ventqe/rigel. It shows Rigel 0.17 "Arch Base" in QEMU on a BIOS boot.

The desktop close-ups and the three workflow figures still use HTML/CSS preview mockups. When real captures of those parts are ready, drop them in this folder and swap them in. No CSS changes are needed.

| File to add | Size | Replaces | Markup to paste inside the existing figure |
| --- | --- | --- | --- |
| `desktop-hero.png` | 1280 x 800 or 16:10 | Done: hero uses `rigel-desktop.png` | `<div class="dsk__frame"><img class="dsk__img" src="assets/img/screens/rigel-desktop.png" alt="..." width="1280" height="800"></div>` |
| `workflow-uname.png` | 1600 x 1000 | First workflow figure | `<img class="wf-shot__img" src="assets/img/screens/workflow-uname.png" alt="Rigel Terminal showing uname -a and /etc/os-release" width="1600" height="1000">` |
| `workflow-git.png` | 1600 x 1000 | Second workflow figure | `<img class="wf-shot__img" src="assets/img/screens/workflow-git.png" alt="Rigel Terminal showing git status, git diff and a piped git log" width="1600" height="1000">` |
| `workflow-agent.png` | 1600 x 1000 | Third workflow figure | `<img class="wf-shot__img" src="assets/img/screens/workflow-agent.png" alt="Rigel Terminal running Claude Code to add a NET OFF badge" width="1600" height="1000">` |
| One image per close-up | 1200 x 800 | Any card in "Inside the desktop" | `<img class="tour-shot__img" src="assets/img/screens/NAME.png" alt="..." width="1200" height="800">` |

Steps for the workflow figures and close-ups:

1. Keep the `<figure>` and its caption line. Replace only the mockup element named in the table.
2. Remove the mockup descendants inside that element, then paste the matching markup.
3. Update the caption so it says "Real screenshot" instead of "Preview mockup". Only do this for images that are genuine captures of the running system.
4. Search `index.html` for `SCREENSHOT SLOT` to find every swap point and the exact alt text already prepared for it.

To refresh the hero image, copy the latest `docs/assets/rigel-desktop.png` from the Rigel repository over `rigel-desktop.png`, then update the version in the hero alt text, caption and the mockup text if it changed.
