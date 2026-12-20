# Real screenshots

All captures on the site are real QEMU captures copied from the Rigel repository, `main` at commit `d996ab8beb90124495704fc0f66ccd861686bf83` (Rigel 0.24 "Monochrome"), folder `docs/assets`. Each is a 1280 x 800 PNG. They show the monochrome 0.24 build: the real Wayland session, the laptop run on the fallback desktop, the apps, setup and installer.

| File | What it shows |
| --- | --- |
| `rigel-session-desktop.png` | Real Wayland session desktop and top bar. |
| `rigel-session-settings.png` | Settings window with the Wi-Fi picker and Touchpad toggles. |
| `rigel-session-htop.png` | htop in a session Terminal window. |
| `rigel-session-browser-menu.png` | Rigel Browser start page as a session window. |
| `rigel-session-browser.png` | Rigel Browser on https://example.com as a session window. |
| `rigel-session-toast.png` | Volume OSD and a top-bar toast. |
| `rigel-session-uefi.png` | The session under UEFI. |
| `rigel-laptop-battery-discharging.png` | Laptop run: battery at 72% DISCHG. |
| `rigel-laptop-battery-charging.png` | Laptop run: battery at 85% CHG. |
| `rigel-laptop-settings-touchpad.png` | Laptop run: Settings with touchpad toggles. |
| `rigel-laptop-wifi-connected.png` | Laptop run: Wi-Fi connected to the test AP. |
| `rigel-laptop-touchpad-tap.png` | Laptop run: touchpad tap. |
| `rigel-laptop-osd-brightness.png` | Laptop run: brightness OSD. |
| `rigel-laptop-osd-volume.png` | Laptop run: volume OSD. |
| `rigel-laptop-lock-screen.png` | Laptop run: fallback lock screen. |
| `rigel-laptop-after-unlock.png` | Laptop run: desktop after unlock. |
| `rigel-desktop.png` | 0.24 desktop after a UEFI install. |
| `rigel-browser-start.png` | Rigel Browser start page, Private by default. |
| `rigel-browser.png` | Same file as `rigel-session-browser.png`. |
| `rigel-store.png` | Rigel Store after installing ripgrep. |
| `rigel-setup-welcome.png` | Rigel Setup, step 1 of 6, Welcome to Rigel 0.24. |
| `rigel-setup.png` | Rigel Setup, step 5 of 6, Privacy. |
| `rigel-installer.png` | Rigel Install, step 4 of 5, Ready to install. |
| `rigel-terminal-vim.png` | vim in a session Terminal window. |
| `rigel-terminal-htop.png` | htop in a session Terminal window. |

Note: the upstream `docs/assets/rigel-session-lock.png` capture is not used. It contains a blue GTK focus border on the password field (about 660 pixels). The lock screen is shown with the monochrome fallback capture.

The command sheet and example output panes are HTML, CSS or labelled example output, not screenshots.

To refresh a capture, copy the newer file from `docs/assets/` on `main` over the matching PNG, then update the alt text and caption if the visible version changes.
