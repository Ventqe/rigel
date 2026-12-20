/* Rigel site, interactive terminal preview.
 * Simulated output only: nothing is executed and no network request is made.
 * Finds every [data-term] root and boots it. Safe on pages without one.
 */
(function () {
  'use strict';

  var PROMPT = 'rigel:~$';
  var MAX_LINES = 250;

  /* Output is a list of [kind, text]. Kind becomes a CSS modifier class. */
  var OUTPUTS = {
    'help': [
      ['dim', 'preview commands:'],
      ['out', 'uname -a: show the Linux kernel and machine'],
      ['out', 'cat /etc/os-release: show the Rigel release name'],
      ['out', 'whoami: show the current user'],
      ['out', 'ls: list the current folder'],
      ['out', 'git status: show working tree status'],
      ['out', 'git status -sb: short status'],
      ['out', 'pacman -Q: list installed packages (example)'],
      ['out', 'rigel-net status: show the network state'],
      ['out', 'rigel-net on: enable the network for this session'],
      ['out', 'rigel-net off: disable the network for this session'],
      ['out', 'rigel-setup: setup wizard message'],
      ['out', 'rigel-install: disk installer message'],
      ['out', 'rigel-store: open Store in the desktop'],
      ['out', 'rigel-store search ripgrep: search the 54-app catalogue'],
      ['out', 'rigel-store info ripgrep: show app details'],
      ['out', 'rigel-store install ripgrep: install with pacman'],
      ['out', 'rigel-store remove ripgrep: remove with pacman'],
      ['out', 'rigel-browser: open the local start page'],
      ['out', 'rigel-browser --version: print the engine string'],
      ['out', 'rigel-browser --net-status: show the browser network state'],
      ['out', 'claude --version: print the Claude Code version'],
      ['out', 'codex --version: print the Codex version'],
      ['out', 'claude: preview a Claude Code session'],
      ['out', 'codex: preview a Codex session'],
      ['out', 'clear: clear the terminal'],
      ['dim', 'Tab completes commands. ArrowUp and ArrowDown recall history. Reset clears history.']
    ],
    'uname -a': [
      ['out', 'Linux rigel 7.3.9-arch1-1 #1 SMP PREEMPT_DYNAMIC x86_64 GNU/Linux'],
      ['dim', 'preview: example output']
    ],
    'uname -sr': [
      ['out', 'Linux 7.3.9-arch1-1'],
      ['dim', 'preview: example output']
    ],
    'cat /etc/os-release': [
      ['out', 'NAME="Rigel"'],
      ['out', 'PRETTY_NAME="Rigel 0.24"'],
      ['out', 'VERSION="0.24 (Monochrome)"'],
      ['out', 'ID=rigel'],
      ['out', 'ID_LIKE=arch'],
      ['dim', 'preview: example output']
    ],
    'whoami': [
      ['out', 'rigel']
    ],
    'ls': [
      ['out', 'README.txt  hello.sh  notes.txt  projects']
    ],
    'rigel-net status': [
      ['out', 'NET OFF: eth0 is down (no DHCP client, no traffic)'],
      ['dim', 'preview: example output']
    ],
    'rigel-net on': [
      ['out', 'NET ON: eth0 is up, IPv4 10.0.2.15'],
      ['dim', 'preview: example output. This page makes no network request.']
    ],
    'rigel-net off': [
      ['out', 'NET OFF: eth0 is down'],
      ['dim', 'preview: example output']
    ],
    'rigel-setup': [
      ['out', 'Rigel Setup is not part of this web preview.'],
      ['dim', 'It runs on the live image. See the setup and install captures on the Desktop page.']
    ],
    'rigel-install': [
      ['out', 'Rigel Install is not part of this web preview.'],
      ['dim', 'It runs on the live image. See the setup and install captures on the Desktop page.']
    ],
    'rigel-store': [
      ['out', 'Rigel Store is a window in the Rigel desktop on the live image.'],
      ['dim', 'This preview simulates a few CLI commands. Try rigel-store search ripgrep.']
    ],
    'rigel-store search ripgrep': [
      ['out', 'ripgrep   Coding / Tools   Written in Rust   not installed'],
      ['dim', '1 app shown of 54   preview: example output']
    ],
    'rigel-store info ripgrep': [
      ['out', 'Name      ripgrep'],
      ['out', 'Source    Official Arch repository'],
      ['out', 'Category  Coding / Tools'],
      ['out', 'Badge     Written in Rust'],
      ['out', 'Package   ripgrep'],
      ['out', 'Command   rg'],
      ['out', 'Licence   MIT OR Unlicense'],
      ['out', 'State     not installed'],
      ['dim', 'preview: example output']
    ],
    'rigel-store install ripgrep': [
      ['out', 'installing ripgrep with pacman...'],
      ['out', 'installed ripgrep. command: rg'],
      ['dim', 'preview: example output. Real installs need rigel-net on.']
    ],
    'rigel-store remove ripgrep': [
      ['out', 'removing ripgrep with pacman...'],
      ['out', 'removed ripgrep'],
      ['dim', 'preview: example output']
    ],
    'rigel-browser': [
      ['out', 'Rigel Browser is a separate app on the live image.'],
      ['dim', 'It opens a local start page in the Wayland session with the network off. Try rigel-browser --version.']
    ],
    'rigel-browser --version': [
      ['out', 'Rigel Browser 0.1.0 (WebKitGTK 4.1 engine; Servo backend planned)']
    ],
    'rigel-browser --net-status': [
      ['out', 'NET OFF'],
      ['dim', 'preview: example output']
    ],
    'rigel-browser --url https://example.com': [
      ['out', 'Network is off. Rigel Browser shows its local Network is off page.'],
      ['out', 'Nothing is sent until you run rigel-net on.'],
      ['dim', 'preview: example output. The real window opens in the Wayland session.']
    ],
    'claude --version': [
      ['out', '2.1.353 (Claude Code)']
    ],
    'codex --version': [
      ['out', 'codex-cli 0.179.0']
    ],
    'git status': [
      ['out', 'On branch main'],
      ['out', 'Your branch is up to date with origin/main.'],
      ['out', ''],
      ['out', 'Changes not staged for commit:'],
      ['out', '  modified:   linux/desktop/src/terminal.rs'],
      ['out', '  modified:   linux/desktop/src/vt.rs'],
      ['out', ''],
      ['out', 'Untracked files:'],
      ['out', '  notes.md'],
      ['out', ''],
      ['dim', 'no changes added to commit (use "git add" to stage a file)'],
      ['dim', 'preview: example output']
    ],
    'git status -sb': [
      ['out', '## main...origin/main'],
      ['out', ' M linux/desktop/src/terminal.rs'],
      ['out', ' M linux/desktop/src/vt.rs'],
      ['out', '?? notes.md'],
      ['dim', 'preview: example output']
    ],
    'pacman -Q': [
      ['out', 'linux 7.3.9.arch1-1'],
      ['out', 'pacman 7.0.0-1'],
      ['out', 'rigel-desktop 0.24-1'],
      ['out', 'git 2.56.1-1'],
      ['out', 'nodejs 26.15.1-1'],
      ['out', 'python 3.14.10-1'],
      ['dim', 'preview: example package list']
    ]
  };

  function agentSession(tool) {
    var open, work, done;
    if (tool === 'claude') {
      open = 'preview: simulated claude session (no network, no model)';
      work = 'reading linux/desktop/src/bar.rs and adding the badge';
      done = 'Done. 1 file changed, 4 insertions(+), 1 deletion(-)';
    } else {
      open = 'preview: simulated codex session (no network, no model)';
      work = 'small plan: inspect the top bar, add the badge, keep the diff short';
      done = 'Done. 1 file changed, 4 insertions(+), 1 deletion(-)';
    }
    return [
      ['agent', open],
      ['cmd', '> add a NET OFF badge to the top bar'],
      ['dim', ''],
      ['dim', work],
      ['dim', ''],
      ['out', '  desktop/src/bar.rs'],
      ['hunk', '  @@ -4,7 +4,11 @@ fn draw_bar(ctx: &mut Ctx) {'],
      ['out', '       draw_clock(ctx, now);'],
      ['add', '+      let label = if net::is_up() { "NET ON" } else { "NET OFF" };'],
      ['add', '+      draw_badge(ctx, label, net::is_up());'],
      ['add', '+'],
      ['del', '-      draw_net_state(ctx, cramped);'],
      ['out', '       draw_power(ctx);'],
      ['out', '   }'],
      ['dim', ''],
      ['out', done],
      ['dim', 'preview complete. Nothing ran outside your browser.']
    ];
  }

  OUTPUTS.claude = agentSession('claude');
  OUTPUTS.codex = agentSession('codex');

  var COMMANDS = Object.keys(OUTPUTS).concat(['clear']).sort();

  var BANNER = [
    ['boot', 'Rigel 0.24 "Monochrome" / tty1'],
    ['boot', 'Linux 7.3.9-arch1-1 x86_64'],
    ['dim', 'Network is off at boot. Nothing leaves the preview.']
  ];

  function normalize(raw) {
    return String(raw == null ? '' : raw).trim().replace(/\s+/g, ' ');
  }

  function makeLine(kind, text) {
    var el = document.createElement('div');
    el.className = 'term-line term-line--' + kind;
    el.textContent = text;
    return el;
  }

  function makePromptLine(command) {
    var el = document.createElement('div');
    el.className = 'term-line term-line--cmd';
    var prompt = document.createElement('span');
    prompt.className = 'term-prompt';
    prompt.textContent = PROMPT;
    var cmd = document.createElement('span');
    cmd.className = 'term-cmd';
    cmd.textContent = command;
    el.appendChild(prompt);
    el.appendChild(document.createTextNode(' '));
    el.appendChild(cmd);
    return el;
  }

  function makeIdleLine() {
    var el = document.createElement('div');
    el.className = 'term-line term-line--cmd term-line--idle';
    var prompt = document.createElement('span');
    prompt.className = 'term-prompt';
    prompt.textContent = PROMPT;
    var caret = document.createElement('span');
    caret.className = 'term-caret';
    el.appendChild(prompt);
    el.appendChild(document.createTextNode(' '));
    el.appendChild(caret);
    return el;
  }

  function boot(root) {
    var output = root.querySelector('[data-term-output]');
    var form = root.querySelector('[data-term-form]');
    var input = root.querySelector('[data-term-input]');
    var picker = root.querySelector('[data-term-picker]');
    var hint = root.querySelector('[data-term-hint]');
    var reset = root.querySelector('[data-term-reset]');
    var live = root.querySelector('[data-term-live]');
    var win = root.querySelector('.term-window');
    if (!output || !form || !input) return;

    var history = [];
    var historyIndex = 0;
    var draft = '';
    var liveTimer = 0;
    var completion = { matches: [], index: -1, hint: null };

    /* Reveal controls only when the script is running. */
    form.hidden = false;
    if (picker) picker.hidden = false;
    if (hint) hint.hidden = false;
    if (reset) reset.hidden = false;

    /* Remove the static no-JS hint now that the demo is live. */
    var staticHint = output.querySelector('.term-line--dim');
    if (staticHint && /Pick a command above/.test(staticHint.textContent || '')) staticHint.remove();

    function focusInput() {
      try { input.focus({ preventScroll: true }); } catch (err) { input.focus(); }
    }

    function announce(message) {
      if (!live) return;
      if (liveTimer) window.clearTimeout(liveTimer);
      live.textContent = '';
      liveTimer = window.setTimeout(function () {
        live.textContent = message;
      }, 40);
    }

    function trimOutput() {
      while (output.children.length > MAX_LINES) {
        output.removeChild(output.firstChild);
      }
    }

    function scrollToEnd() {
      output.scrollTop = output.scrollHeight;
    }

    function appendLine(kind, text) {
      output.appendChild(makeLine(kind, text));
      trimOutput();
    }

    function appendPromptLine(command) {
      output.appendChild(makePromptLine(command));
      trimOutput();
    }

    function clearOutput() {
      clearCompletionHint();
      while (output.firstChild) output.removeChild(output.firstChild);
      output.appendChild(makeIdleLine());
      scrollToEnd();
    }

    function clearCompletionHint() {
      if (completion.hint && completion.hint.parentNode) completion.hint.parentNode.removeChild(completion.hint);
      completion.matches = [];
      completion.index = -1;
      completion.hint = null;
    }

    function showCompletionHint(matches) {
      clearCompletionHint();
      var hintLine = makeLine('dim', 'Tab: ' + matches.join('   '));
      hintLine.classList.add('term-line--complete');
      var idle = output.querySelector('.term-line--idle');
      if (idle && idle.parentNode === output) output.insertBefore(hintLine, idle);
      else output.appendChild(hintLine);
      completion.matches = matches;
      completion.index = -1;
      completion.hint = hintLine;
      scrollToEnd();
    }

    function moveCaretToEnd() {
      window.setTimeout(function () {
        try { input.setSelectionRange(input.value.length, input.value.length); } catch (err) { /* noop */ }
      }, 0);
    }

    function completeInput() {
      var value = input.value;
      if (!value || !/\S/.test(value)) { clearCompletionHint(); return false; }
      if (completion.hint && completion.matches.length > 1 && completion.index >= 0 && value === completion.matches[completion.index]) {
        completion.index = (completion.index + 1) % completion.matches.length;
        input.value = completion.matches[completion.index];
        moveCaretToEnd();
        announce('Candidate: ' + input.value);
        return true;
      }
      clearCompletionHint();
      var matches = COMMANDS.filter(function (cmd) { return cmd.indexOf(value) === 0; });
      if (!matches.length) return false;
      if (matches.length === 1) {
        input.value = matches[0];
        moveCaretToEnd();
        announce('Completed: ' + input.value);
        return true;
      }
      var prefix = matches[0];
      for (var i = 1; i < matches.length; i++) {
        while (prefix && matches[i].indexOf(prefix) !== 0) prefix = prefix.slice(0, -1);
      }
      if (value !== prefix) {
        input.value = prefix;
        moveCaretToEnd();
        announce('Completed to: ' + prefix);
        return true;
      }
      showCompletionHint(matches);
      completion.index = 0;
      input.value = matches[0];
      moveCaretToEnd();
      announce('Candidates: ' + matches.join(', '));
      return true;
    }

    function clearHistory() {
      history = [];
      historyIndex = 0;
      draft = '';
    }

    function resetSession() {
      clearOutput();
      removeIdle();
      BANNER.forEach(function (pair) {
        appendLine(pair[0], pair[1]);
      });
      output.appendChild(makeIdleLine());
      clearHistory();
      input.value = '';
      scrollToEnd();
      announce('Terminal reset. Screen and history cleared.');
    }

    function removeIdle() {
      var idle = output.querySelector('.term-line--idle');
      if (idle && idle.parentNode === output) output.removeChild(idle);
    }

    function runCommand(raw, options) {
      var command = normalize(raw);
      var opts = options || {};
      if (!command) return;

      removeIdle();
      appendPromptLine(command);

      if (command === 'clear') {
        clearOutput();
        announce('Terminal cleared. History kept. Reset clears history.');
        return;
      }

      var lines = OUTPUTS[command];

      if (!lines) {
        var first = command.split(' ')[0];
        if (first === 'git') {
          appendLine('out', 'preview: only "git status" and "git status -sb" are simulated here.');
          appendLine('dim', 'Type help to see the full command list.');
        } else if (first === 'rigel-store') {
          appendLine('out', 'preview: try rigel-store search ripgrep, info ripgrep, install ripgrep or remove ripgrep.');
          appendLine('dim', 'Type help to see the full command list.');
        } else if (first === 'rigel-browser') {
          appendLine('out', 'preview: try rigel-browser, rigel-browser --version or rigel-browser --net-status.');
          appendLine('dim', 'Type help to see the full command list.');
        } else if (first === 'rigel-setup' || first === 'rigel-install') {
          appendLine('out', 'Rigel ' + (first === 'rigel-setup' ? 'Setup' : 'Install') + ' is not part of this web preview.');
          appendLine('dim', 'It runs on the live image. See the captures above.');
        } else {
          appendLine('out', 'bash: ' + first + ': command not found');
          appendLine('dim', 'Type help to see the commands in this preview.');
        }
      } else {
        lines.forEach(function (pair) {
          appendLine(pair[0], pair[1]);
        });
      }

      scrollToEnd();
      if (opts.announce !== false) announce('Command ran: ' + command);
    }

    function submit(raw) {
      clearCompletionHint();
      var command = normalize(raw);
      if (!command) return;
      if (history[history.length - 1] !== command) history.push(command);
      historyIndex = history.length;
      draft = '';
      runCommand(command);
    }

    form.addEventListener('submit', function (event) {
      event.preventDefault();
      var value = input.value;
      input.value = '';
      submit(value);
      focusInput();
    });

    input.addEventListener('input', clearCompletionHint);

    input.addEventListener('keydown', function (event) {
      var key = event.key;
      if (key === 'Tab' && !event.shiftKey) {
        if (completeInput()) event.preventDefault();
        return;
      }
      clearCompletionHint();
      if (key === 'ArrowUp') {
        if (!history.length) return;
        event.preventDefault();
        if (historyIndex === history.length) draft = input.value;
        historyIndex = Math.max(0, historyIndex - 1);
        input.value = history[historyIndex];
        moveCaretToEnd();
      } else if (key === 'ArrowDown') {
        if (!history.length) return;
        event.preventDefault();
        if (historyIndex < history.length) {
          historyIndex += 1;
          input.value = historyIndex === history.length ? draft : history[historyIndex];
          window.setTimeout(function () {
            try { input.setSelectionRange(input.value.length, input.value.length); } catch (err) { /* noop */ }
          }, 0);
        }
      } else if ((event.ctrlKey || event.metaKey) && (key === 'l' || key === 'L')) {
        event.preventDefault();
        clearOutput();
        announce('Terminal cleared. History kept. Reset clears history.');
      }
    });

    if (picker) {
      picker.addEventListener('click', function (event) {
        var target = event.target;
        if (!target || typeof target.closest !== 'function') return;
        var button = target.closest('[data-term-cmd]');
        if (!button || !picker.contains(button)) return;
        var command = normalize(button.getAttribute('data-term-cmd') || '');
        if (!command) return;
        submit(command);
        /* Pointer users expect to type next. Keyboard activation keeps focus on the button. */
        if (event.detail > 0) focusInput();
      });
    }

    if (reset) {
      reset.addEventListener('click', function () {
        resetSession();
        focusInput();
      });
    }

    if (win) {
      win.addEventListener('click', function (event) {
        var target = event.target;
        if (!target || target.closest('button, a, input, label, form')) return;
        var selection = '';
        try { selection = (window.getSelection && window.getSelection().toString()) || ''; } catch (err) { selection = ''; }
        if (selection) return;
        focusInput();
      });
    }

    /* Start with a clean idle prompt after the static transcript. */
    output.appendChild(makeIdleLine());
    scrollToEnd();
  }

  function init() {
    var roots = document.querySelectorAll('[data-term]');
    Array.prototype.forEach.call(roots, function (root) {
      try {
        boot(root);
      } catch (err) {
        if (window.console && typeof window.console.warn === 'function') {
          window.console.warn('Rigel terminal preview failed to start.', err);
        }
      }
    });
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', init, { once: true });
  } else {
    init();
  }
})();
