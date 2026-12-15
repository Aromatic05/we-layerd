(function() {
  if (window.__weweb_installed) return;
  window.__weweb_installed = true;

  var audioListeners = [];
  window.wallpaperRegisterAudioListener = function(cb) {
    if (typeof cb === 'function' && audioListeners.indexOf(cb) === -1) {
      audioListeners.push(cb);
    }
  };
  window.wallpaperRemoveAudioListener = function(cb) {
    var idx = audioListeners.indexOf(cb);
    if (idx !== -1) audioListeners.splice(idx, 1);
  };
  window.__weweb_pushAudio = function(samples) {
    for (var i = 0; i < audioListeners.length; i++) {
      try { audioListeners[i](samples); } catch (e) {}
    }
  };

  var mediaBuckets = { status: [], properties: [], playback: [], thumbnail: [], timeline: [] };
  var mediaLatest = {};
  function regMedia(type, cb) {
    if (typeof cb !== 'function') return;
    mediaBuckets[type].push(cb);
    if (mediaLatest[type] !== undefined) {
      try { cb(mediaLatest[type]); } catch (e) {}
    }
  }
  window.wallpaperRegisterMediaStatusListener = function(cb) { regMedia('status', cb); };
  window.wallpaperRegisterMediaPropertiesListener = function(cb) { regMedia('properties', cb); };
  window.wallpaperRegisterMediaPlaybackListener = function(cb) { regMedia('playback', cb); };
  window.wallpaperRegisterMediaThumbnailListener = function(cb) { regMedia('thumbnail', cb); };
  window.wallpaperRegisterMediaTimelineListener = function(cb) { regMedia('timeline', cb); };
  window.__weweb_pushMedia = function(type, payload) {
    if (!mediaBuckets[type]) return;
    mediaLatest[type] = payload;
    var list = mediaBuckets[type];
    for (var i = 0; i < list.length; i++) {
      try { list[i](payload); } catch (e) {}
    }
  };

  var pendingUserProps = null;
  var pendingGeneralProps = null;
  var currentListener = window.wallpaperPropertyListener;
  function flushListener(listener) {
    if (typeof listener !== 'object' || listener === null) return;
    if (pendingGeneralProps !== null && typeof listener.applyGeneralProperties === 'function') {
      try { listener.applyGeneralProperties(pendingGeneralProps); } catch (e) {}
    }
    if (pendingUserProps !== null && typeof listener.applyUserProperties === 'function') {
      try { listener.applyUserProperties(pendingUserProps); } catch (e) {}
    }
  }
  try {
    Object.defineProperty(window, 'wallpaperPropertyListener', {
      configurable: true,
      enumerable: true,
      get: function() { return currentListener; },
      set: function(val) {
        currentListener = val;
        flushListener(val);
      }
    });
  } catch (e) {}

  window.__weweb_applyUserProperties = function(props) {
    pendingUserProps = props;
    flushListener(window.wallpaperPropertyListener);
  };
  window.__weweb_applyGeneralProperties = function(props) {
    pendingGeneralProps = props;
    flushListener(window.wallpaperPropertyListener);
  };
  window.__weweb_setPaused = function(paused) {
    var listener = window.wallpaperPropertyListener;
    if (listener && typeof listener.setPaused === 'function') {
      try { listener.setPaused(!!paused); } catch (e) {}
    }
    var media = document.querySelectorAll('video, audio');
    for (var i = 0; i < media.length; i++) {
      try {
        if (paused) media[i].pause();
        else if (media[i].autoplay) media[i].play().catch(function(){});
      } catch (e) {}
    }
  };
  window.__weweb_setAudio = function(muted, volume) {
    var media = document.querySelectorAll('video, audio');
    for (var i = 0; i < media.length; i++) {
      try {
        media[i].muted = !!muted;
        media[i].volume = Math.max(0, Math.min(1, volume));
      } catch (e) {}
    }
  };
})();
