// The public door's waiting page (castled/src/door/apps.rs): this device asked to open a
// sensitive app and waits for an admin of the castle to approve it. It asks the box now and
// then, and opens the app the moment the answer is yes.
(function () {
  'use strict';

  var FIRST_LOOK = 3000;
  var LOOK_EVERY = 4000;
  var AFTER_ERROR = 10000;
  var base = document.body.getAttribute('data-base') || '';
  var app = document.body.getAttribute('data-app');
  var text = document.getElementById('wait-text');
  if (!app || !text) return;

  function look() {
    fetch(base + '/api/v1/apps/' + encodeURIComponent(app) + '/approval', { credentials: 'same-origin', cache: 'no-store' }).then(function (r) {
      if (r.status === 401) { text.textContent = 'You are signed out. Open it again from Castle.'; return null; }
      if (!r.ok) throw new Error('not now');
      return r.json();
    }).then(function (b) {
      if (!b) return;
      if (b.approved) { location.reload(); return; }
      if (b.refused) { text.textContent = 'An admin did not let this device open it.'; return; }
      setTimeout(look, LOOK_EVERY);
    }).catch(function () { setTimeout(look, AFTER_ERROR); });
  }

  setTimeout(look, FIRST_LOOK);
})();
