// The public door's member page (castled/src/door.rs): the castle's Shared folder, to look
// at, download and add to. Plain script, no build step; every call goes to this same box.
(function () {
  'use strict';

  var BASE = document.body.getAttribute('data-base') || '';
  var API = BASE + '/api/v1';
  var ROOT = 'Shared';
  var DOOR_HEADER = 'X-Castle-Door';
  var SWIPE_MIN = 50;
  var PICTURE = /^image\//;
  var MOVIE = /^video\//;

  var $ = function (id) { return document.getElementById(id); };
  var here = ROOT;
  var items = [];
  var showing = -1;
  var again = '';

  function q(path) { return encodeURIComponent(path); }

  function signedOut() {
    document.body.insertAdjacentHTML('afterbegin', '<section class="gone"><h1>You are signed out</h1><p><a id="again">Sign in to Castle again</a>.</p></section>');
    var link = $('again');
    if (again) link.href = again;
  }

  function call(path) {
    return fetch(API + path, { credentials: 'same-origin', cache: 'no-store' }).then(function (r) {
      if (r.status === 401) { signedOut(); throw new Error('signed out'); }
      if (!r.ok) return r.json().catch(function () { return {}; }).then(function (b) { throw new Error(b.error || 'Castle could not do that'); });
      return r.json();
    });
  }

  function crumbs() {
    var nav = $('crumbs');
    nav.textContent = '';
    var parts = here.split('/');
    parts.forEach(function (part, i) {
      if (i) { var sep = document.createElement('span'); sep.textContent = '/'; nav.appendChild(sep); }
      var b = document.createElement('button');
      b.type = 'button';
      b.textContent = part;
      var target = parts.slice(0, i + 1).join('/');
      b.addEventListener('click', function () { open(target); });
      nav.appendChild(b);
    });
    nav.scrollLeft = nav.scrollWidth;
  }

  function tile(item, i) {
    var li = document.createElement('li');
    li.style.setProperty('--i', String(Math.min(i, 30)));
    var b = document.createElement('button');
    b.type = 'button';
    b.className = 'tile' + (item.kind === 'folder' ? ' folder' : '');
    b.setAttribute('aria-label', item.name);
    if (item.kind !== 'folder' && (PICTURE.test(item.mime) || MOVIE.test(item.mime))) {
      var img = document.createElement('img');
      img.alt = '';
      img.loading = 'lazy';
      img.decoding = 'async';
      img.addEventListener('load', function () { img.classList.add('ready'); });
      img.addEventListener('error', function () { img.replaceWith(glyph(MOVIE.test(item.mime) ? '▶' : '▣')); });
      img.src = API + '/thumb?path=' + q(item.id);
      b.appendChild(img);
      if (MOVIE.test(item.mime)) { var play = document.createElement('span'); play.className = 'play'; play.textContent = '▶'; b.appendChild(play); }
    } else {
      b.appendChild(glyph(item.kind === 'folder' ? '▰' : '▤'));
      var label = document.createElement('span');
      label.className = 'label';
      label.textContent = item.name;
      b.appendChild(label);
    }
    b.addEventListener('click', function () {
      if (item.kind === 'folder') open(item.id); else view(i);
    });
    li.appendChild(b);
    return li;
  }

  function glyph(text) {
    var g = document.createElement('span');
    g.className = 'glyph';
    g.setAttribute('aria-hidden', 'true');
    g.textContent = text;
    return g;
  }

  function open(path) {
    here = path;
    crumbs();
    $('status').hidden = false;
    $('status').textContent = 'Opening…';
    return call('/list?path=' + q(path)).then(function (list) {
      items = list.filter(function (n) { return !n.trashed; }).sort(function (a, b) {
        if ((a.kind === 'folder') !== (b.kind === 'folder')) return a.kind === 'folder' ? -1 : 1;
        return (b.modified || 0) - (a.modified || 0);
      });
      var grid = $('grid');
      grid.textContent = '';
      items.forEach(function (item, i) { grid.appendChild(tile(item, i)); });
      $('status').hidden = items.length > 0;
      $('status').textContent = 'Nothing here yet. Tap Upload to add photos, videos or files.';
      if (history.state?.path !== path) history.pushState({ path: path }, '', '#' + encodeURI(path));
    }).catch(function (err) { $('status').textContent = err.message; });
  }

  function view(i) {
    var files = items.filter(function (n) { return n.kind !== 'folder'; });
    var item = items[i];
    if (!item || item.kind === 'folder') return;
    showing = i;
    var stage = $('stage');
    stage.textContent = '';
    var src = API + '/file?path=' + q(item.id);
    var el;
    if (PICTURE.test(item.mime)) {
      el = document.createElement('img');
      el.alt = item.name;
      el.src = src;
    } else if (MOVIE.test(item.mime)) {
      el = document.createElement('video');
      el.controls = true;
      el.playsInline = true;
      el.preload = 'metadata';
      el.src = src;
    } else {
      el = document.createElement('p');
      el.className = 'other';
      el.textContent = item.name + ' — use Download to open it.';
    }
    stage.appendChild(el);
    $('viewer-name').textContent = item.name;
    $('download').href = src;
    $('download').setAttribute('download', item.name);
    $('prev').hidden = $('next').hidden = files.length < 2;
    $('viewer').hidden = false;
    $('close').focus();
  }

  function step(by) {
    for (var i = showing + by; i >= 0 && i < items.length; i += by) {
      if (items[i].kind !== 'folder') return view(i);
    }
  }

  function closeViewer() {
    $('viewer').hidden = true;
    $('stage').textContent = '';
    showing = -1;
  }

  function upload(files) {
    var list = Array.prototype.slice.call(files);
    if (!list.length) return;
    var total = list.reduce(function (s, f) { return s + f.size; }, 0) || 1;
    var done = 0;
    var into = here;
    $('progress').hidden = false;
    function next(n) {
      if (n >= list.length) {
        $('progress-text').textContent = list.length === 1 ? 'Uploaded.' : list.length + ' files uploaded.';
        setTimeout(function () { $('progress').hidden = true; }, 2500);
        return open(into);
      }
      var file = list[n];
      $('progress-text').textContent = 'Uploading ' + (n + 1) + ' of ' + list.length + ': ' + file.name;
      var xhr = new XMLHttpRequest();
      xhr.open('PUT', API + '/upload?parent=' + q(into) + '&name=' + q(file.name) + '&size=' + file.size);
      xhr.setRequestHeader(DOOR_HEADER, '1');
      xhr.upload.onprogress = function (e) { $('fill').style.width = Math.round(((done + e.loaded) / total) * 100) + '%'; };
      xhr.onload = function () {
        if (xhr.status === 401) return signedOut();
        if (xhr.status >= 400) {
          var said = '';
          try { said = JSON.parse(xhr.responseText).error; } catch (e) { said = ''; }
          $('progress-text').textContent = file.name + ' was not uploaded: ' + (said || 'Castle refused it') + '.';
          return;
        }
        done += file.size;
        next(n + 1);
      };
      xhr.onerror = function () { $('progress-text').textContent = 'The connection dropped while uploading ' + file.name + '. Try again.'; };
      xhr.send(file);
    }
    next(0);
  }

  function start() {
    $('upload').addEventListener('change', function (e) { upload(e.target.files); e.target.value = ''; });
    $('signout').addEventListener('click', function () {
      fetch(BASE + '/signout', { method: 'POST', credentials: 'same-origin', headers: { 'X-Castle-Door': '1' } }).then(function () { location.href = again || (BASE + '/'); });
    });
    $('close').addEventListener('click', closeViewer);
    $('prev').addEventListener('click', function () { step(-1); });
    $('next').addEventListener('click', function () { step(1); });
    document.addEventListener('keydown', function (e) {
      if ($('viewer').hidden) return;
      if (e.key === 'Escape') closeViewer();
      if (e.key === 'ArrowLeft') step(-1);
      if (e.key === 'ArrowRight') step(1);
    });
    var startX = null;
    $('stage').addEventListener('touchstart', function (e) { startX = e.touches[0].clientX; }, { passive: true });
    $('stage').addEventListener('touchend', function (e) {
      if (startX == null) return;
      var dx = e.changedTouches[0].clientX - startX;
      startX = null;
      if (Math.abs(dx) > SWIPE_MIN) step(dx < 0 ? 1 : -1);
    });
    window.addEventListener('popstate', function (e) {
      if (!$('viewer').hidden) return closeViewer();
      if (e.state && e.state.path) open(e.state.path);
    });

    fetch(BASE + '/me', { credentials: 'same-origin', cache: 'no-store' }).then(function (r) {
      return r.json().then(function (b) { return { ok: r.ok, body: b }; });
    }).then(function (me) {
      again = me.body.again || '';
      if (!me.ok) return signedOut();
      $('castle').textContent = me.body.castle ? me.body.castle.charAt(0).toUpperCase() + me.body.castle.slice(1) : 'Castle';
      document.title = $('castle').textContent + ' · Castle';
      $('upload-label').hidden = false;
      $('signout').hidden = false;
      var start = decodeURI((location.hash || '').slice(1));
      history.replaceState({ path: ROOT }, '', '#' + ROOT);
      open(start && (start === ROOT || start.indexOf(ROOT + '/') === 0) ? start : ROOT);
    }).catch(function () { $('status').textContent = 'Castle could not be reached. Try again in a moment.'; });
  }

  if (!document.querySelector('.gone')) start();
})();
