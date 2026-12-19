# Real screenshots

All captures on the site are real QEMU captures copied from the Rigel repository, branch `main`, commit `822ad81`. Each is 1280 x 800 PNG.

| File | Source on `main` | Used by | Note |
| --- | --- | --- | --- |
| `rigel-desktop.png` | `docs/assets/rigel-desktop.png` | Hero, FIG. 01. Rigel 0.18 desktop. | Top bar reads 0.18. |
| `rigel-terminal-vim.png` | `docs/assets/rigel-terminal-vim.png` | Real Terminal, FIG. 05. | Top bar reads 0.20. Current in 0.21. |
| `rigel-terminal-htop.png` | `docs/assets/rigel-terminal-htop.png` | Real Terminal, FIG. 06. | Top bar reads 0.20. Current in 0.21. |
| `rigel-setup.png` | `docs/assets/rigel-setup.png` | Setup and install, FIG. 07. Rigel Setup step 1 of 6. | 0.18 capture, kept in 0.21. |
| `rigel-store.png` | `docs/assets/rigel-store.png` | Store, FIG. 08. Store window after installing ripgrep. | Top bar in the image reads 0.18. Store ships in 0.21. |
| `rigel-browser.png` | `docs/assets/rigel-browser.png` | Browser, FIG. 09. Browser on https://example.com. | QEMU under Xvfb, because the current desktop has no display server. |

The top bar sketch, command sheet and example output panes are HTML, CSS or labelled example output, not screenshots.

To refresh a capture, copy the newer file from `docs/assets/` on `main` over the matching PNG and update the alt text and caption if the visible version changes.
