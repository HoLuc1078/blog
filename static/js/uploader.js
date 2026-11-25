/* 分片上传（编辑页与 /files 共用）
   init -> chunk × N -> complete，XHR 带片内进度，localStorage 记 uid 实现断点续传。
   文件不进内存：file.slice() 一片一片发（默认 4MB，由服务端 init 决定）。 */
(function () {
  "use strict";
  var KEY = "petal.up.";
  var MAX_TRIES = 3;

  function csrf() {
    var m = document.querySelector('meta[name="csrf-token"]');
    return m ? m.getAttribute("content") : "";
  }

  function postJSON(url, body) {
    return fetch(url, {
      method: "POST",
      credentials: "same-origin",
      headers: { "X-CSRF-Token": csrf(), "Content-Type": "application/json" },
      body: JSON.stringify(body || {})
    }).then(function (res) {
      return res.json().catch(function () { return {}; }).then(function (j) {
        if (!j.ok && j.error) throw new Error(j.error);
        if (!res.ok && !j.error) throw new Error("HTTP " + res.status);
        return j;
      });
    });
  }

  function postChunk(url, blob, onBytes) {
    return new Promise(function (resolve, reject) {
      var xhr = new XMLHttpRequest();
      xhr.open("POST", url, true);
      xhr.setRequestHeader("X-CSRF-Token", csrf());
      xhr.setRequestHeader("Content-Type", "application/octet-stream");
      xhr.upload.onprogress = function (e) {
        if (onBytes && e.lengthComputable) onBytes(e.loaded);
      };
      xhr.onload = function () {
        var j = {};
        try { j = JSON.parse(xhr.responseText || "{}"); } catch (e) { /* ignore */ }
        if (xhr.status >= 200 && xhr.status < 300 && j.ok) resolve(j);
        else reject(new Error(j.error || ("HTTP " + xhr.status)));
      };
      xhr.onerror = function () { reject(new Error("网络中断")); };
      xhr.ontimeout = function () { reject(new Error("上传超时")); };
      xhr.send(blob);
    });
  }

  function wait(ms) {
    return new Promise(function (r) { setTimeout(r, ms); });
  }

  function fmtSize(n) {
    n = Number(n) || 0;
    if (n < 1024) return n + " B";
    if (n < 1024 * 1024) return (n / 1024).toFixed(1) + " KB";
    if (n < 1024 * 1024 * 1024) return (n / 1024 / 1024).toFixed(2) + " MB";
    return (n / 1024 / 1024 / 1024).toFixed(2) + " GB";
  }

  function upload(file, opt) {
    opt = opt || {};
    var onProgress = opt.onProgress || function () {};
    var resumeKey = KEY + encodeURIComponent(file.name || "") + ":" + file.size +
      ":" + (file.lastModified || 0);
    var saved = null;
    try { saved = JSON.parse(localStorage.getItem(resumeKey) || "null"); } catch (e) { /* ignore */ }

    var uid = "", chunkSize = 0, total = 0, sent = 0;

    function saveState() {
      try {
        localStorage.setItem(resumeKey, JSON.stringify({ uid: uid, at: Date.now() }));
      } catch (e) { /* 无痕模式等：续传退化成整传 */ }
    }
    function clearState() {
      try { localStorage.removeItem(resumeKey); } catch (e) { /* ignore */ }
    }
    function chunkLen(i) {
      return i === total - 1 ? file.size - chunkSize * (total - 1) : chunkSize;
    }
    function report(loadedInChunk) {
      onProgress(Math.min(file.size, sent + (loadedInChunk || 0)), file.size,
                 file.size ? Math.min(1, (sent + (loadedInChunk || 0)) / file.size) : 1);
    }
    function sendChunk(i, done) {
      var start = i * chunkSize;
      var blob = file.slice(start, start + chunkLen(i));
      var tries = 0;
      function go() {
        tries++;
        return postChunk("/api/upload/chunk?uid=" + encodeURIComponent(uid) + "&index=" + i,
                         blob, report).then(function () {
          sent += chunkLen(i);
          done[i] = 1;
          report(0);
        }).catch(function (err) {
          if (tries >= MAX_TRIES) throw err;
          return wait(tries * 800).then(go);     // 断网重连后接着传这一片
        });
      }
      return go();
    }

    onProgress(0, file.size, 0);
    return postJSON("/api/upload/init", {
      name: file.name || "file", size: file.size,
      uid: (saved && saved.uid) || ""
    }).then(function (j) {
      uid = j.uid;
      chunkSize = j.chunk_size;
      total = j.total;
      saveState();
      var done = {};
      (j.received || []).forEach(function (i) { done[i] = 1; });
      sent = 0;
      for (var i = 0; i < total; i++) if (done[i]) sent += chunkLen(i);
      report(0);
      var chain = Promise.resolve();
      var missing = [];
      for (var k = 0; k < total; k++) if (!done[k]) missing.push(k);
      missing.forEach(function (idx) {
        chain = chain.then(function () { return sendChunk(idx, done); });
      });
      return chain;
    }).then(function () {
      return postJSON("/api/upload/complete", { uid: uid });
    }).then(function (j) {
      clearState();
      onProgress(file.size, file.size, 1);
      return j.file;
    });
  }

  window.petalUpload = upload;
  window.petalUpload.fmtSize = fmtSize;
})();
