/* 发布页（洛谷风格全屏编辑器）：
   编辑/预览 双标签、快捷插入 Markdown 与 LaTeX、本地草稿、发布表单 */
(function () {
  "use strict";
  function $(id) { return document.getElementById(id); }
  var titleEl = $("edTitle");
  var contentEl = $("edContent");
  var summaryEl = $("edSummary");
  var tagsEl = $("edTags");
  var tagInputEl = $("edTagInput");
  var tagListEl = $("edTagList");
  var pinEl = $("edPin");
  var createdEl = $("edCreated");
  var iconEl = $("edIcon");
  var previewEl = $("edPreview");
  var draftEl = $("draftState");
  var countEl = $("edCount");
  var badgeEl = $("edDraftBadge");
  var aid = document.body.getAttribute("data-aid") || "";
  var status = document.body.getAttribute("data-status") || "";
  var DRAFT_KEY = "petal.draft." + (aid || "new");

  function flagValues() {
    return [].slice.call(document.querySelectorAll(".ed-flag:checked"))
      .map(function (c) { return c.value; });
  }

  /* ---------- 标签（= 文章分类，可多个） ---------- */
  var MAX_TAGS = 12, MAX_TAG_LEN = 20;
  var tags = (tagsEl ? (tagsEl.value || "") : "").split(",")
    .map(function (s) { return s.trim(); })
    .filter(function (s) { return s; })
    .slice(0, MAX_TAGS);

  function renderTags() {
    if (tagsEl) tagsEl.value = tags.join(",");
    if (!tagListEl) return;
    tagListEl.textContent = "";
    tags.forEach(function (t) {
      var chip = document.createElement("span");
      chip.className = "tag-edit-item";
      var name = document.createElement("span");
      name.className = "tag-edit-name";
      name.textContent = t;
      var del = document.createElement("button");
      del.type = "button";
      del.className = "tag-edit-del";
      del.title = "移除";
      del.setAttribute("aria-label", "移除标签 " + t);
      del.innerHTML = '<svg class="icon" aria-hidden="true" focusable="false">' +
        '<use href="#icon-close"></use></svg>';
      del.addEventListener("click", function () {
        tags = tags.filter(function (x) { return x !== t; });
        renderTags();
        scheduleDraft();
      });
      chip.appendChild(name);
      chip.appendChild(del);
      tagListEl.appendChild(chip);
    });
  }

  function addTag(raw) {
    var t = String(raw == null ? "" : raw).replace(/\s+/g, " ").trim();
    if (t) {
      if (t.length > MAX_TAG_LEN) t = t.slice(0, MAX_TAG_LEN);
      if (tags.indexOf(t) < 0 && tags.length < MAX_TAGS) tags.push(t);
      renderTags();
      scheduleDraft();
    }
    if (tagInputEl) tagInputEl.value = "";
  }

  function tagValues() { return tags.slice(); }

  if (tagInputEl) {
    tagInputEl.addEventListener("keydown", function (e) {
      if (e.key === "Enter" || e.key === "," || e.key === "，") {
        e.preventDefault();
        addTag(tagInputEl.value);
      } else if (e.key === "Backspace" && !tagInputEl.value && tags.length) {
        tags.pop();
        renderTags();
        scheduleDraft();
      }
    });
    tagInputEl.addEventListener("blur", function () { addTag(tagInputEl.value); });
  }
  var tagAddBtn = $("edTagAdd");
  if (tagAddBtn) {
    tagAddBtn.addEventListener("click", function () {
      addTag(tagInputEl ? tagInputEl.value : "");
    });
  }

  /* ---------- 文章图标（27 个本地自绘 + iconfont 那整套：可搜索、可随机） ---------- */
  var iconPicks = [].slice.call(document.querySelectorAll("#edIconPicks .icon-pick"));
  var iconSearchEl = $("edIconSearch");
  var iconCountEl = $("edIconCount");
  var iconRandomBtn = $("edIconRandom");

  function setIcon(name) {
    if (iconEl) iconEl.value = name || "";
    iconPicks.forEach(function (b) {
      b.classList.toggle("on", b.getAttribute("data-icon") === name);
    });
  }
  iconPicks.forEach(function (b) {
    b.addEventListener("click", function () {
      setIcon(b.getAttribute("data-icon"));
      scheduleDraft();
    });
  });

  function filterIcons() {
    var q = (iconSearchEl ? iconSearchEl.value : "").trim().toLowerCase();
    var shown = 0;
    iconPicks.forEach(function (b) {
      var name = (b.getAttribute("data-icon") || "").toLowerCase();
      var hit = !q || name.indexOf(q) >= 0;
      b.hidden = !hit;
      if (hit) shown++;
    });
    if (iconCountEl) {
      iconCountEl.textContent = q
        ? "匹配 " + shown + " / " + iconPicks.length + " 个图标"
        : "共 " + iconPicks.length + " 个图标";
    }
  }
  if (iconSearchEl) {
    iconSearchEl.addEventListener("input", filterIcons);
    iconSearchEl.addEventListener("keydown", function (e) {
      if (e.key === "Enter" || e.key === "Escape") {
        e.preventDefault();
        if (e.key === "Escape") { iconSearchEl.value = ""; filterIcons(); }
      }
    });
  }
  if (iconRandomBtn) {
    iconRandomBtn.addEventListener("click", function () {
      if (!iconPicks.length) return;
      var pick = iconPicks[Math.floor(Math.random() * iconPicks.length)];
      var name = pick.getAttribute("data-icon") || "";
      setIcon(name);
      if (pick.scrollIntoView) pick.scrollIntoView({ block: "nearest" });
      scheduleDraft();
      toast("随机图标：" + name, "ok");
    });
  }

  /* ---------- Ctrl+B / Ctrl+I：给选中的文字套上标记 ---------- */
  function applyInsert(pre, suf) {
    var v = contentEl.value, s = contentEl.selectionStart, e = contentEl.selectionEnd;
    var sel = v.slice(s, e);
    contentEl.value = v.slice(0, s) + pre + sel + suf + v.slice(e);
    var cursor = s + pre.length + sel.length;
    contentEl.focus();
    contentEl.setSelectionRange(cursor, cursor);
    onInput();
  }

  /* ---------- 快捷键（Ctrl+B / Ctrl+I 插入标记） ---------- */
  document.addEventListener("keydown", function (e) {
    if (e.ctrlKey || e.metaKey) {
      var k = (e.key || "").toLowerCase();
      if (k === "s") { e.preventDefault(); saveDraft(true); }
      else if (k === "enter") { e.preventDefault(); submitForm(); }
      else if (k === "b") { e.preventDefault(); applyInsert("**", "**"); }
      else if (k === "i") { e.preventDefault(); applyInsert("*", "*"); }
    }
  });

  /* ---------- 统计 / 输入联动 ---------- */
  var saveTimer = null;
  function onInput() {
    var v = contentEl.value;
    countEl.textContent = v.length + " 字 · " + (v.split("\n").length) + " 行";
    clearTimeout(saveTimer);
    saveTimer = setTimeout(function () { saveDraft(false); }, 900);
    markStale();
  }
  titleEl.addEventListener("input", function () {
    clearTimeout(saveTimer);
    saveTimer = setTimeout(function () { saveDraft(false); }, 900);
  });
  summaryEl.addEventListener("input", function () {
    clearTimeout(saveTimer);
    saveTimer = setTimeout(function () { saveDraft(false); }, 900);
  });
  if (tagInputEl) tagInputEl.addEventListener("input", scheduleDraft);
  if (pinEl) pinEl.addEventListener("input", scheduleDraft);
  if (createdEl) createdEl.addEventListener("input", scheduleDraft);
  [].slice.call(document.querySelectorAll(".ed-flag")).forEach(function (c) {
    c.addEventListener("change", scheduleDraft);
  });
  function scheduleDraft() {
    clearTimeout(saveTimer);
    saveTimer = setTimeout(function () { saveDraft(false); }, 900);
  }
  contentEl.addEventListener("input", onInput);
  contentEl.addEventListener("keyup", onInput);

  /* ---------- 本地草稿 ---------- */
  function saveDraft(notify) {
    try {
      var data = {
        t: titleEl.value, c: contentEl.value, s: summaryEl.value,
        tags: tagValues(),
        pin: pinEl ? pinEl.value : "0",
        created: createdEl ? createdEl.value : "",
        flags: flagValues(),
        icon: iconEl ? iconEl.value : "",
        files: upFiles.slice(-50),
        ts: Date.now()
      };
      localStorage.setItem(DRAFT_KEY, JSON.stringify(data));
      var hm = new Date().toTimeString().slice(0, 5);
      if (draftEl) draftEl.textContent = "草稿 " + hm;
      if (notify) toast("草稿已保存", "ok");
    } catch (e) { /* localStorage 不可用则忽略 */ }
  }
  function restoreDraft() {
    var raw;
    try { raw = localStorage.getItem(DRAFT_KEY); } catch (e) { return; }
    if (!raw) return;
    var d;
    try { d = JSON.parse(raw); } catch (e) { return; }
    if (!d || typeof d.c !== "string") return;
    if (Array.isArray(d.files)) {
      d.files.forEach(function (f) {
        if (!f || !f.url || !f.name) return;
        var dup = upFiles.some(function (x) { return x.url === f.url; });
        if (dup) return;
        upFiles.push(f);
        renderDone(f, true);
      });
    }
    if (aid && !contentEl.value && d.ts) return; // 编辑旧文章不自动覆盖
    if (!contentEl.value && d.c) {
      titleEl.value = d.t || "";
      contentEl.value = d.c;
      summaryEl.value = d.s || "";
      if (Array.isArray(d.tags)) {
        tags = d.tags.filter(function (s) { return typeof s === "string" && s; })
          .slice(0, MAX_TAGS);
      }
      renderTags();
      if (pinEl) pinEl.value = d.pin || "0";
      if (createdEl && d.created) createdEl.value = d.created;
      if (Array.isArray(d.flags)) {
        [].slice.call(document.querySelectorAll(".ed-flag")).forEach(function (c) {
          c.checked = d.flags.indexOf(c.value) >= 0;
        });
      }
      if (d.icon) setIcon(d.icon);
      toast("已恢复草稿 " + new Date(d.ts).toLocaleString(), "ok");
      onInput();
    }
  }

  /* ---------- 预览（服务端渲染，与最终一致；KaTeX 前端渲染） ---------- */
  var stale = true;
  function markStale() { stale = true; }
  function renderPreview() {
    var v = contentEl.value;
    previewEl.innerHTML = '<p class="dim small">渲染中…</p>';
    postJSON("/api/preview", { md: v }).then(function (j) {
      if (j.ok) {
        previewEl.innerHTML = j.html;
        window.renderMath(previewEl);
        window.attachCodeCopy(previewEl);
        stale = false;
      } else if (j.error) {
        previewEl.innerHTML = '<p class="dim small">预览失败：' + j.error + "</p>";
      }
    }).catch(function () {
      previewEl.innerHTML = '<p class="dim small">网络异常，请稍后再试</p>';
    });
  }

  var tabs = document.querySelectorAll(".tab-btn");
  function setTab(name) {
    tabs.forEach(function (t) {
      var on = t.getAttribute("data-tab") === name;
      t.classList.toggle("active", on);
    });
    var editOn = name === "edit";
    contentEl.hidden = !editOn;
    previewEl.hidden = editOn;
    if (!editOn && stale) renderPreview();
    if (!editOn) contentEl.blur();
    if (editOn) contentEl.focus();
  }
  tabs.forEach(function (t) {
    t.addEventListener("click", function () { setTab(t.getAttribute("data-tab")); });
  });

  /* ---------- 发布 / 存草稿（都是 fetch，成功才清本地草稿） ---------- */
  var submitting = false;

  function payload(st) {
    return {
      title: titleEl.value.trim(),
      content: contentEl.value,
      summary: summaryEl.value.trim(),
      tags: tagValues(),
      pin: pinEl ? pinEl.value : 0,
      created: createdEl ? createdEl.value : "",
      flags: flagValues(),
      icon: iconEl ? iconEl.value : "",
      status: st
    };
  }

  function clearLocalDraft() {
    try {
      localStorage.removeItem(DRAFT_KEY);
    } catch (e) { /* ignore */ }
  }

  function send(st) {
    if (submitting) return;
    var body = payload(st);
    if (!body.title) { toast("请填写标题", "err"); titleEl.focus(); return; }
    if (st !== "draft" && !body.content.trim()) {
      toast("正文不能为空", "err"); contentEl.focus(); return;
    }
    if (st === "draft" && status === "published" && aid) {
      if (!window.confirm("存为草稿后访客就看不到这篇文章了，确定吗？")) return;
    }
    submitting = true;
    setPublishText(st === "draft" ? "保存中…" : "发布中…");
    var url = aid ? "/a/" + aid + "/edit" : "/write";
    postJSON(url, body)
      .then(function (j) {
        submitting = false;
        setPublishText("");
        if (j.need_owner) {
          location.href = "/admin?next=" + encodeURIComponent(url);
          return;
        }
        if (j.ok && (j.id || aid)) {
          var id = j.id || aid;
          clearLocalDraft();
          if (st === "draft") {
            status = "draft";
            if (badgeEl) badgeEl.hidden = false;
            if (!aid) {                                  // 新草稿：留在编辑页，地址换成这篇文章
              aid = String(id);
              DRAFT_KEY = "petal.draft." + aid;
              try { history.replaceState(null, "", "/a/" + aid + "/edit"); } catch (e) { /* ignore */ }
            }
            toast("已存草稿", "ok");
          } else {
            window.location.href = "/a/" + id;
          }
        } else {
          toast(j.error || "保存失败，请重试", "err");
        }
      })
      .catch(function () {
        submitting = false;
        setPublishText("");
        toast("网络异常，保存失败", "err");
      });
  }

  function submitForm() { send("published"); }

  function setPublishText(txt) {
    var p2 = $("edPublish2");
    if (p2) p2.textContent = txt || "发布 / 更新";
  }
  var p2 = $("edPublish2");
  if (p2) p2.addEventListener("click", submitForm);
  var save2 = $("edSave2");
  if (save2) save2.addEventListener("click", function () { send("draft"); });

  /* ---------- 附件：分片上传 / 断点续传（服务端只在合并完成后才入库） ---------- */
  var dropEl = $("edDrop");
  var filesEl = $("edFiles");
  var pickBtn = $("edPick");
  var upListEl = $("edUpList");
  var UP_KEY = "petal.uploads." + (aid || "new");
  var upFiles = [];        // 已上传成功的附件（跟着本地草稿一起存）
  var upTasks = [];

  function csrfMeta() {
    var m = document.querySelector('meta[name="csrf-token"]');
    return m ? m.getAttribute("content") : "";
  }

  function fmtSize(n) {
    n = Number(n) || 0;
    if (n < 1024) return n + " B";
    if (n < 1024 * 1024) return (n / 1024).toFixed(1) + " KB";
    if (n < 1024 * 1024 * 1024) return (n / 1048576).toFixed(1) + " MB";
    return (n / 1073741824).toFixed(2) + " GB";
  }

  function upMap() {
    try { return JSON.parse(localStorage.getItem(UP_KEY) || "{}") || {}; }
    catch (e) { return {}; }
  }
  function upMapSave(map) {
    try { localStorage.setItem(UP_KEY, JSON.stringify(map)); } catch (e) { /* ignore */ }
  }

  function mkBar() {
    var bar = document.createElement("div");
    bar.className = "up-bar";
    var fill = document.createElement("i");
    bar.appendChild(fill);
    return { bar: bar, fill: fill };
  }

  /* 上传中 / 已完成的文件卡片 */
  function upCard(name, size) {
    var card = document.createElement("div");
    card.className = "up-item";
    var nm = document.createElement("div");
    nm.className = "up-name";
    nm.textContent = name;
    nm.title = name + " · " + fmtSize(size);
    var b = mkBar();
    var meta = document.createElement("div");
    meta.className = "up-meta dim small";
    var status = document.createElement("span");
    var pct = document.createElement("span");
    meta.appendChild(status);
    meta.appendChild(pct);
    var acts = document.createElement("div");
    acts.className = "up-acts";
    card.appendChild(nm);
    card.appendChild(b.bar);
    card.appendChild(meta);
    card.appendChild(acts);
    return { card: card, fill: b.fill, status: status, pct: pct, acts: acts };
  }

  function addBtn(parent, label, cls, fn) {
    var btn = document.createElement("button");
    btn.type = "button";
    btn.className = "btn ghost tiny" + (cls ? " " + cls : "");
    btn.textContent = label;
    btn.addEventListener("click", fn);
    parent.appendChild(btn);
    return btn;
  }

  function setBar(ui, percent, note) {
    ui.fill.style.width = Math.max(0, Math.min(100, percent)) + "%";
    if (note) ui.status.textContent = note;
    ui.pct.textContent = Math.round(percent) + "%";
  }

  function insertMd(text) {
    if (!contentEl) return;
    var v = contentEl.value, s = contentEl.selectionStart, e = contentEl.selectionEnd;
    contentEl.value = v.slice(0, s) + text + v.slice(e);
    var pos = s + text.length;
    contentEl.focus();
    contentEl.setSelectionRange(pos, pos);
    onInput();
  }

  function mdFor(f) {
    var label = (f.name || "file").replace(/\]/g, "\\]");
    if ((f.mime || "").indexOf("image/") === 0) return "![" + label + "](" + f.url + ")";
    return "[" + label + "](" + f.url + ")";
  }

  /* 已完成的文件：进度条 100%，可插入 / 复制链接 */
  function renderDone(f, quiet) {
    var ui = upCard(f.name, f.size);
    ui.card.classList.add("done");
    ui.card.setAttribute("data-url", f.url);
    setBar(ui, 100, "已上传");
    addBtn(ui.acts, "插入", "", function () {
      insertMd(mdFor(f));
      toast("已插入", "ok");
    });
    addBtn(ui.acts, "复制链接", "", function () {
      var url = f.url;
      if (navigator.clipboard) {
        navigator.clipboard.writeText(location.origin + url).then(function () {
          toast("链接已复制", "ok");
        });
      }
    });
    upListEl.appendChild(ui.card);
    if (!quiet) {
      upFiles.push(f);
      scheduleDraft();
    }
    return ui;
  }

  function startTask(task) {
    task.paused = false;
    task.cancelled = false;
    setBar(task.ui, task.size ? 0 : 100, "准备中…");
    task.ui.acts.textContent = "";
    addBtn(task.ui.acts, "暂停", "", function () {
      task.paused = true;
      if (task.xhr) task.xhr.abort();
      task.ui.acts.textContent = "";
      addBtn(task.ui.acts, "继续", "accent", function () { startTask(task); });
      addBtn(task.ui.acts, "取消", "", function () { dropTask(task); });
      setBar(task.ui, task.pct || 0, "已暂停");
    });
    addBtn(task.ui.acts, "取消", "", function () { dropTask(task); });
    var saved = task.uid || (upMap()[task.key] || {}).uid || "";
    postJSON("/api/upload/init", {
      name: task.name, size: task.size, mime: task.mime, uid: saved
    }).then(function (j) {
      if (!j.ok) throw new Error(j.need_owner ? "站长口令未解锁" : (j.error || "初始化失败"));
      task.uid = j.uid;
      task.chunk = j.chunk || 4 * 1024 * 1024;
      var m = upMap();
      m[task.key] = { uid: j.uid, name: task.name, size: task.size };
      upMapSave(m);
      var total = Math.max(1, Math.ceil(task.size / task.chunk));
      var have = {};
      (j.uploaded || []).forEach(function (i) { have[i] = 1; });
      if (j.uploaded && j.uploaded.length) {
        setBar(task.ui, Math.min(99, j.uploaded.length * 100 / total), "续传中…");
      }
      var chain = Promise.resolve();
      for (var i = 0; i < total; i++) {
        (function (idx) {
          if (have[idx]) return;
          chain = chain.then(function () {
            if (task.paused || task.cancelled) throw new Error("已暂停");
            return putChunk(task, idx, total);
          });
        })(i);
      }
      return chain;
    }).then(function () {
      if (task.cancelled) return;
      if (task.paused) return;
      return postJSON("/api/upload/" + task.uid + "/complete", {}).then(function (j) {
        if (!j.ok) throw new Error(j.error || "合并失败");
        var f = { name: j.name, url: j.url, size: j.size, mime: j.mime || task.mime };
        task.ui.card.remove();
        upTasks = upTasks.filter(function (t) { return t !== task; });
        var ui = renderDone(f, false);
        ui.card.classList.add("fresh");
        insertMd(mdFor(f));
        toast("已上传并插入：" + f.name, "ok");
      });
    }).catch(function (e) {
      if (task.cancelled) return;
      if (task.paused) { setBar(task.ui, task.pct || 0, "已暂停"); return; }
      setBar(task.ui, task.pct || 0, "失败：" + (e && e.message ? e.message : "未知错误"));
      task.ui.acts.textContent = "";
      addBtn(task.ui.acts, "重试", "accent", function () { startTask(task); });
      addBtn(task.ui.acts, "取消", "", function () { dropTask(task); });
    });
  }

  function putChunk(task, idx, total) {
    var start = idx * task.chunk;
    var end = Math.min(task.size, start + task.chunk);
    var blob = task.file.slice(start, end);
    return new Promise(function (resolve, reject) {
      var xhr = new XMLHttpRequest();
      task.xhr = xhr;
      xhr.open("POST", "/api/upload/" + task.uid + "/chunk/" + idx, true);
      xhr.setRequestHeader("X-CSRF-Token", csrfMeta());
      xhr.setRequestHeader("Content-Type", "application/octet-stream");
      xhr.upload.onprogress = function (ev) {
        if (!ev.lengthComputable) return;
        var pct = (start + ev.loaded) * 100 / Math.max(1, task.size);
        task.pct = pct;
        setBar(task.ui, pct, fmtSize(start + ev.loaded) + " / " + fmtSize(task.size) +
               " · 第 " + (idx + 1) + "/" + total + " 段");
      };
      xhr.onload = function () {
        var j = null;
        try { j = JSON.parse(xhr.responseText); } catch (e) { /* ignore */ }
        if (xhr.status >= 200 && xhr.status < 300 && j && j.ok) resolve(j);
        else reject(new Error((j && j.error) || ("HTTP " + xhr.status)));
      };
      xhr.onerror = function () { reject(new Error("网络异常")); };
      xhr.onabort = function () { reject(new Error("已暂停")); };
      xhr.send(blob);
    });
  }

  function dropTask(task) {
    task.cancelled = true;
    task.paused = true;
    if (task.xhr) task.xhr.abort();
    task.ui.card.remove();
    upTasks = upTasks.filter(function (t) { return t !== task; });
  }

  function addFiles(fileList) {
    [].slice.call(fileList || []).forEach(function (f) {
      var key = f.name + ":" + f.size + ":" + (f.lastModified || 0);
      var ui = upCard(f.name, f.size);
      upListEl.appendChild(ui.card);
      setBar(ui, 0, "等待中…");
      var task = {
        file: f, key: key, uid: "", name: f.name, size: f.size,
        mime: f.type || "", pct: 0, paused: false, cancelled: false, ui: ui
      };
      upTasks.push(task);
      startTask(task);
    });
  }

  if (pickBtn && filesEl) {
    pickBtn.addEventListener("click", function () { filesEl.click(); });
    filesEl.addEventListener("change", function () {
      addFiles(filesEl.files);
      filesEl.value = "";
    });
  }
  if (dropEl) {
    ["dragenter", "dragover"].forEach(function (ev) {
      dropEl.addEventListener(ev, function (e) {
        e.preventDefault();
        dropEl.classList.add("over");
      });
    });
    ["dragleave", "drop"].forEach(function (ev) {
      dropEl.addEventListener(ev, function (e) {
        e.preventDefault();
        dropEl.classList.remove("over");
      });
    });
    dropEl.addEventListener("drop", function (e) {
      if (e.dataTransfer && e.dataTransfer.files) addFiles(e.dataTransfer.files);
    });
  }

  /* ---------- 启动 ---------- */
  renderTags();
  setIcon(iconEl ? iconEl.value : "");
  restoreDraft();
  onInput();
  setTab("edit");
})();
