/* Rigel site interactions: mobile nav, header state, active section, desktop clock, desktop parallax, reveal on scroll. */
(function () {
  'use strict';

  function $(selector, root) {
    return (root || document).querySelector(selector);
  }

  function $$(selector, root) {
    return Array.prototype.slice.call((root || document).querySelectorAll(selector));
  }

  function on(target, type, handler, options) {
    if (target && typeof target.addEventListener === 'function') {
      target.addEventListener(type, handler, options);
    }
  }

  function reduceMotion() {
    return typeof window.matchMedia === 'function' &&
      window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  }

  function ready(fn) {
    if (document.readyState === 'loading') {
      document.addEventListener('DOMContentLoaded', fn, { once: true });
    } else {
      fn();
    }
  }

  /* 1. Mobile navigation ------------------------------------------------- */
  function initNav() {
    var toggle = $('[data-nav-toggle]');
    var nav = $('#site-nav');
    if (!toggle || !nav) return;

    var labelEl = $('[data-nav-label]', toggle);
    var isOpen = false;

    function setState(open, returnFocus) {
      isOpen = !!open;
      nav.classList.toggle('is-open', isOpen);
      document.body.classList.toggle('nav-open', isOpen);
      toggle.setAttribute('aria-expanded', isOpen ? 'true' : 'false');
      toggle.setAttribute('aria-label', isOpen ? 'Close menu' : 'Open menu');
      if (labelEl) labelEl.textContent = isOpen ? 'Close' : 'Menu';
      if (!isOpen && returnFocus) toggle.focus();
    }

    on(toggle, 'click', function () {
      setState(!isOpen, false);
    });

    on(nav, 'click', function (event) {
      var target = event.target;
      if (isOpen && target && typeof target.closest === 'function' && target.closest('a')) {
        setState(false, false);
      }
    });

    on(document, 'keydown', function (event) {
      if (isOpen && (event.key === 'Escape' || event.key === 'Esc')) {
        setState(false, true);
      }
    });

    if (typeof window.matchMedia === 'function') {
      var wide = window.matchMedia('(min-width: 1081px)');
      var onWide = function (event) {
        if (event.matches && isOpen) setState(false, false);
      };
      if (typeof wide.addEventListener === 'function') {
        wide.addEventListener('change', onWide);
      } else if (typeof wide.addListener === 'function') {
        wide.addListener(onWide);
      }
    }
  }

  /* 2. Header scroll state ------------------------------------------------ */
  function initHeaderState() {
    var header = $('.site-header');
    if (!header) return;

    var queued = false;

    function update() {
      queued = false;
      if (window.pageYOffset > 8) {
        header.setAttribute('data-scrolled', 'true');
      } else {
        header.removeAttribute('data-scrolled');
      }
    }

    on(window, 'scroll', function () {
      if (queued) return;
      queued = true;
      window.requestAnimationFrame(update);
    }, { passive: true });

    update();
  }

  /* 3. Active section in the nav ----------------------------------------- */
  function initActiveSection() {
    var nav = $('#site-nav');
    if (!nav) return;

    var sections = $$('main section[id]').filter(function (section, index, list) {
      return list.indexOf(section) === index && section.id;
    });
    if (!sections.length) return;

    var links = $$('.nav-link', nav);
    if (!links.length) return;

    var linkFor = {};
    links.forEach(function (link) {
      var href = link.getAttribute('href') || '';
      if (href.charAt(0) === '#' && href.length > 1) {
        linkFor[href.slice(1)] = link;
      }
    });

    var current = null;

    function activate(id) {
      if (id === current) return;
      if (current && linkFor[current]) {
        linkFor[current].classList.remove('is-active');
        linkFor[current].removeAttribute('aria-current');
      }
      current = id;
      if (id && linkFor[id]) {
        linkFor[id].classList.add('is-active');
        linkFor[id].setAttribute('aria-current', 'location');
      }
    }

    function sectionAtMiddle() {
      var middle = window.innerHeight * 0.45;
      var found = null;
      sections.forEach(function (section) {
        var rect = section.getBoundingClientRect();
        if (rect.top <= middle && rect.bottom > middle && linkFor[section.id]) found = section.id;
      });
      return found;
    }

    if (typeof window.IntersectionObserver === 'function') {
      var visible = [];
      var observer = new window.IntersectionObserver(function (entries) {
        entries.forEach(function (entry) {
          var id = entry.target.id;
          var at = visible.indexOf(id);
          if (entry.isIntersecting) {
            if (at === -1) visible.push(id);
          } else if (at !== -1) {
            visible.splice(at, 1);
          }
        });
        var next = sections.filter(function (section) {
          return visible.indexOf(section.id) !== -1 && linkFor[section.id];
        })[0];
        if (next) {
          activate(next.id);
        } else {
          var fallback = sectionAtMiddle();
          if (fallback) activate(fallback);
        }
      }, { rootMargin: '-45% 0px -50% 0px', threshold: 0 });

      sections.forEach(function (section) {
        if (linkFor[section.id]) observer.observe(section);
      });

      on(window, 'scroll', function () {
        if (!visible.length) {
          var id = sectionAtMiddle();
          if (id) activate(id);
        }
      }, { passive: true });
    } else {
      var ticking = false;
      on(window, 'scroll', function () {
        if (ticking) return;
        ticking = true;
        window.requestAnimationFrame(function () {
          ticking = false;
          var id = sectionAtMiddle();
          if (id) activate(id);
        });
      }, { passive: true });
    }

    var initial = sectionAtMiddle();
    if (initial) activate(initial);
  }

  /* 4. Desktop clock ------------------------------------------------------ */
  function initClock() {
    var clocks = $$('[data-rigel-clock]');
    if (!clocks.length) return;

    function pad(n) {
      return n < 10 ? '0' + n : String(n);
    }

    function tick() {
      var now = new Date();
      var text = pad(now.getHours()) + ':' + pad(now.getMinutes());
      clocks.forEach(function (clock) {
        if (clock.textContent !== text) clock.textContent = text;
      });
    }

    tick();
    window.setInterval(tick, 20000);
  }

  /* 5. Desktop mockup scroll parallax ------------------------------------ */
  function initDesktopMotion() {
    var roots = $$('[data-dsk]');
    if (!roots.length || reduceMotion()) return;

    var queued = false;

    function update() {
      queued = false;
      var vh = window.innerHeight || document.documentElement.clientHeight;
      roots.forEach(function (root) {
        var rect = root.getBoundingClientRect();
        if (rect.bottom < -120 || rect.top > vh + 120) return;
        var span = vh / 2 + rect.height / 2;
        var offset = (rect.top + rect.height / 2 - vh / 2) / span;
        var shift = Math.max(-1, Math.min(1, -offset));
        root.style.setProperty('--dsk-shift', shift.toFixed(3));
      });
    }

    function request() {
      if (queued) return;
      queued = true;
      window.requestAnimationFrame(update);
    }

    on(window, 'scroll', request, { passive: true });
    on(window, 'resize', request, { passive: true });
    update();
  }

  /* 6. Reveal on scroll --------------------------------------------------- */
  function initReveal() {
    var items = $$('[data-reveal]');
    if (!items.length) return;

    function showAll() {
      items.forEach(function (item) { item.classList.add('is-visible'); });
    }

    if (reduceMotion() || typeof window.IntersectionObserver !== 'function') {
      showAll();
      return;
    }

    var pending = [];
    var observer = new window.IntersectionObserver(function (entries) {
      entries.forEach(function (entry) {
        if (!entry.isIntersecting) return;
        entry.target.classList.add('is-visible');
        observer.unobserve(entry.target);
        var at = pending.indexOf(entry.target);
        if (at !== -1) pending.splice(at, 1);
      });
    }, { threshold: 0.08, rootMargin: '0px 0px -40px 0px' });

    function revealInOrAboveViewport() {
      var limit = window.innerHeight || document.documentElement.clientHeight;
      pending.slice().forEach(function (item) {
        if (item.getBoundingClientRect().top < limit) {
          item.classList.add('is-visible');
          observer.unobserve(item);
          pending.splice(pending.indexOf(item), 1);
        }
      });
    }

    items.forEach(function (item) {
      if (item.classList.contains('is-visible')) return;
      pending.push(item);
      observer.observe(item);
    });

    revealInOrAboveViewport();
    on(window, 'load', revealInOrAboveViewport);
    on(window, 'hashchange', revealInOrAboveViewport);
    on(window, 'pageshow', revealInOrAboveViewport);
  }

  function safe(name, fn) {
    try {
      fn();
    } catch (err) {
      if (window.console && typeof window.console.warn === 'function') {
        window.console.warn('Rigel site: ' + name + ' failed.', err);
      }
    }
  }

  ready(function () {
    document.documentElement.setAttribute('data-rigel-js', 'true');
    safe('nav', initNav);
    safe('header state', initHeaderState);
    safe('active section', initActiveSection);
    safe('clock', initClock);
    safe('desktop motion', initDesktopMotion);
    safe('reveal', initReveal);
  });
})();
