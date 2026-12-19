/* Rigel site: mobile navigation, header rule state, active section marker.
 * No reveal animations, no parallax, no tracking. Safe with JS off.
 */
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

  function ready(fn) {
    if (document.readyState === 'loading') {
      document.addEventListener('DOMContentLoaded', fn, { once: true });
    } else {
      fn();
    }
  }

  function initNav() {
    var toggle = $('[data-nav-toggle]');
    var nav = $('#site-nav');
    if (!toggle || !nav) return;

    var label = $('[data-nav-label]', toggle);
    var isOpen = false;

    function setState(open, returnFocus, moveFocus) {
      var wasOpen = isOpen;
      isOpen = !!open;
      nav.classList.toggle('is-open', isOpen);
      toggle.setAttribute('aria-expanded', isOpen ? 'true' : 'false');
      toggle.setAttribute('aria-label', isOpen ? 'Close menu' : 'Open menu');
      if (label) label.textContent = isOpen ? 'Close' : 'Menu';

      if (isOpen) {
        if (moveFocus) {
          var first = $('a', nav);
          if (first) {
            window.requestAnimationFrame(function () {
              try { first.focus({ preventScroll: true }); } catch (err) { first.focus(); }
            });
          }
        }
      } else if (wasOpen && returnFocus) {
        toggle.focus();
      }
    }

    on(toggle, 'click', function () {
      setState(!isOpen, false, true);
    });

    on(nav, 'click', function (event) {
      var target = event.target;
      if (isOpen && target && typeof target.closest === 'function' && target.closest('a')) {
        setState(false, false, false);
      }
    });

    on(document, 'keydown', function (event) {
      if (isOpen && (event.key === 'Escape' || event.key === 'Esc')) {
        setState(false, true, false);
      }
    });

    on(document, 'click', function (event) {
      if (!isOpen) return;
      var target = event.target;
      if (target && (nav.contains(target) || toggle.contains(target))) return;
      setState(false, false, false);
    });

    if (typeof window.matchMedia === 'function') {
      var wide = window.matchMedia('(min-width: 1081px)');
      var onWide = function (event) {
        if (event.matches && isOpen) setState(false, false, false);
      };
      if (typeof wide.addEventListener === 'function') {
        wide.addEventListener('change', onWide);
      } else if (typeof wide.addListener === 'function') {
        wide.addListener(onWide);
      }
    }
  }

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

  function initActiveSection() {
    var nav = $('#site-nav');
    if (!nav) return;

    var links = $$('.nav-link', nav);
    if (!links.length) return;

    var linkFor = {};
    links.forEach(function (link) {
      var href = link.getAttribute('href') || '';
      if (href.charAt(0) === '#' && href.length > 1) {
        linkFor[href.slice(1)] = link;
      }
    });

    var sections = $$('main section[id]').filter(function (section) {
      return !!linkFor[section.id];
    });
    if (!sections.length) return;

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
      var middle = (window.innerHeight || document.documentElement.clientHeight) * 0.45;
      var found = null;
      sections.forEach(function (section) {
        var rect = section.getBoundingClientRect();
        if (rect.top <= middle && rect.bottom > middle) found = section.id;
      });
      return found;
    }

    var ticking = false;

    function check() {
      ticking = false;
      var id = sectionAtMiddle();
      if (id) activate(id);
    }

    on(window, 'scroll', function () {
      if (ticking) return;
      ticking = true;
      window.requestAnimationFrame(check);
    }, { passive: true });

    on(window, 'resize', function () {
      if (ticking) return;
      ticking = true;
      window.requestAnimationFrame(check);
    }, { passive: true });

    check();
  }

  ready(function () {
    document.documentElement.setAttribute('data-rigel-js', 'true');
    try { initNav(); } catch (err) { /* noop */ }
    try { initHeaderState(); } catch (err) { /* noop */ }
    try { initActiveSection(); } catch (err) { /* noop */ }
  });
})();
