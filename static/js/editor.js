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
  var problemEl = $("edProblem");
  var problemWrapEl = $("edProblemWrap");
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

  // 原题链接只对「题解」文章有意义：打了题解标签才显示这个输入框
  function syncProblem() {
    if (!problemWrapEl) return;
    problemWrapEl.hidden = tags.indexOf("题解") < 0;
  }

  function renderTags() {
    if (tagsEl) tagsEl.value = tags.join(",");
    syncProblem();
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
  if (problemEl) problemEl.addEventListener("input", scheduleDraft);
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
        problem: problemEl ? problemEl.value.trim() : "",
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
      if (problemEl && d.problem) problemEl.value = d.problem;
      syncProblem();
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
      problem: problemEl ? problemEl.value.trim() : "",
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

  /* ---------- 附件上传（仅站长）：粘贴 / 拖入 / 侧栏选择，一律走分片上传 ---------- */
  var uploadsEl = $("edUploads");
  var fileInputEl = $("edFileInput");
  var dropEl = $("edDrop");
  var pickEl = $("edPick");

  function fmtSize(n) {
    return window.petalUpload && window.petalUpload.fmtSize
      ? window.petalUpload.fmtSize(n) : (n + " B");
  }

  function copyText(text, okMsg) {
    function done() { toast(okMsg || "已复制", "ok"); }
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(text).then(done, function () { fallbackCopy(text, done); });
    } else fallbackCopy(text, done);
  }
  function fallbackCopy(text, done) {
    var ta = document.createElement("textarea");
    ta.value = text;
    ta.style.position = "fixed";
    ta.style.opacity = "0";
    document.body.appendChild(ta);
    ta.select();
    try { document.execCommand("copy"); done(); } catch (e) { toast("复制失败", "err"); }
    ta.remove();
  }

  /* 插入文本并选中其中一段（占位符可直接被覆盖输入） */
  function insertTemplate(tpl, selFrom, selTo) {
    var v = contentEl.value, s = contentEl.selectionStart, e = contentEl.selectionEnd;
    contentEl.value = v.slice(0, s) + tpl + v.slice(e);
    setTab("edit");
    contentEl.focus();
    if (selFrom == null) selFrom = tpl.length;
    if (selTo == null) selTo = selFrom;
    contentEl.setSelectionRange(s + selFrom, s + selTo);
    onInput();
  }

  /* 上传中的占位行：文件名 + 进度条 + 百分比，传完原地换成正常的附件行 */
  function addPendingItem(file) {
    var row = document.createElement("div");
    row.className = "ed-up-item ed-up-pending";
    var head = document.createElement("span");
    head.className = "ed-up-ext";
    var m = /\.([a-z0-9]{1,5})$/i.exec(file.name || "");
    head.textContent = m ? m[1].toUpperCase() : "…";
    var body = document.createElement("div");
    body.className = "ed-up-body";
    var name = document.createElement("div");
    name.className = "ed-up-name";
    var label = document.createElement("span");
    label.textContent = (file.name || "文件") + " · " + fmtSize(file.size);
    var pct = document.createElement("span");
    pct.className = "ed-up-pct";
    pct.textContent = "0%";
    name.appendChild(label);
    name.appendChild(pct);
    var bar = document.createElement("div");
    bar.className = "ed-up-progress";
    var fill = document.createElement("i");
    fill.className = "ed-up-bar";
    bar.appendChild(fill);
    body.appendChild(name);
    body.appendChild(bar);
    row.appendChild(head);
    row.appendChild(body);
    if (uploadsEl) uploadsEl.insertBefore(row, uploadsEl.firstChild);
    return {
      el: row,
      set: function (p) {
        var v = Math.max(0, Math.min(100, Math.round((p || 0) * 100)));
        pct.textContent = v + "%";
        fill.style.width = v + "%";
      },
      fail: function (msg) {
        row.classList.remove("ed-up-pending");
        row.classList.add("ed-up-failed");
        pct.textContent = msg || "失败";
        fill.style.width = "100%";
      },
      drop: function () { if (row.parentNode) row.parentNode.removeChild(row); }
    };
  }

  function addUploadItem(f, ph) {
    if (!uploadsEl) return;
    var row = document.createElement("div");
    row.className = "ed-up-item";
    var head;
    if (f.kind === "image") {
      head = document.createElement("img");
      head.className = "ed-up-thumb";
      head.src = f.url;
      head.alt = "";
    } else {
      head = document.createElement("span");
      head.className = "ed-up-ext";
      head.textContent = String(f.ext || "file").toUpperCase().slice(0, 4);
    }
    var body = document.createElement("div");
    body.className = "ed-up-body";
    var name = document.createElement("div");
    name.className = "ed-up-name";
    name.textContent = (f.name || "文件") + " · " + fmtSize(f.size);
    var md = document.createElement("div");
    md.className = "ed-up-md";
    md.textContent = f.markdown;
    var acts = document.createElement("div");
    acts.className = "ed-up-acts";
    function act(label, fn) {
      var b = document.createElement("button");
      b.type = "button";
      b.textContent = label;
      b.addEventListener("click", fn);
      return b;
    }
    acts.appendChild(act("插入正文", function () { insertTemplate(f.markdown + "\n"); }));
    acts.appendChild(act("复制 Markdown", function () { copyText(f.markdown, "Markdown 已复制"); }));
    acts.appendChild(act("复制直链", function () { copyText(f.abs_url || f.url, "直链已复制"); }));
    body.appendChild(name);
    body.appendChild(md);
    body.appendChild(acts);
    row.appendChild(head);
    row.appendChild(body);
    uploadsEl.insertBefore(row, ph && ph.parentNode === uploadsEl ? ph : uploadsEl.firstChild);
    if (ph) ph.drop();
    while (uploadsEl.children.length > 12) {
      var last = uploadsEl.lastChild;
      if (!last || last.classList.contains("ed-up-pending")) break;
      uploadsEl.removeChild(last);
    }
  }

  /* 逐个上传（并发容易把带宽切成碎片，进度也看不清） */
  function uploadFiles(files, autoInsert) {
    var list = Array.prototype.slice.call(files || []);
    if (!list.length) return Promise.resolve();
    if (!window.petalUpload) { toast("上传脚本没加载出来，刷新一下", "err"); return Promise.resolve(); }
    var results = [];
    var okCount = 0;
    var chain = Promise.resolve();
    list.forEach(function (file) {
      var ph = addPendingItem(file);
      chain = chain.then(function () {
        return window.petalUpload(file, {
          onProgress: function (sent, total, pct) { ph.set(pct); }
        }).then(function (entry) {
          okCount++;
          results.push(entry);
          addUploadItem(entry, ph.el);
        }).catch(function (err) {
          ph.fail((err && err.message) || "上传失败");
          toast((err && err.message) || "上传失败", "err");
        });
      });
    });
    return chain.then(function () {
      if (autoInsert && results.length) {
        insertTemplate(results.map(function (f) { return f.markdown; }).join("\n") + "\n");
      }
      if (okCount) toast("已上传 " + okCount + " 个文件", "ok");
    });
  }

  /* 粘贴：剪贴板里有图片就自动上传（纯文本粘贴照旧交给浏览器） */
  contentEl.addEventListener("paste", function (e) {
    var items = (e.clipboardData && e.clipboardData.items) || [];
    var files = [];
    for (var i = 0; i < items.length; i++) {
      if (items[i].kind === "file" && /^image\//i.test(items[i].type || "")) {
        var fl = items[i].getAsFile();
        if (fl) files.push(fl);
      }
    }
    if (!files.length) return;
    e.preventDefault();
    uploadFiles(files, true);
  });

  /* 拖拽：文件拖到编辑区或侧栏方块都会上传 */
  function hasFiles(dt) {
    if (!dt) return false;
    var t = dt.types || [];
    for (var i = 0; i < t.length; i++) { if (t[i] === "Files") return true; }
    return false;
  }
  contentEl.addEventListener("dragenter", function (e) {
    if (!hasFiles(e.dataTransfer)) return;
    e.preventDefault();
    contentEl.classList.add("ed-drop");
  });
  contentEl.addEventListener("dragover", function (e) {
    if (!hasFiles(e.dataTransfer)) return;
    e.preventDefault();
    contentEl.classList.add("ed-drop");
  });
  contentEl.addEventListener("dragleave", function () { contentEl.classList.remove("ed-drop"); });
  contentEl.addEventListener("drop", function (e) {
    if (!e.dataTransfer || !e.dataTransfer.files || !e.dataTransfer.files.length) return;
    e.preventDefault();
    contentEl.classList.remove("ed-drop");
    uploadFiles(e.dataTransfer.files, true);
  });

  if (dropEl) {
    ["dragenter", "dragover"].forEach(function (ev) {
      dropEl.addEventListener(ev, function (e) {
        if (!hasFiles(e.dataTransfer)) return;
        e.preventDefault();
        dropEl.classList.add("over");
      });
    });
    dropEl.addEventListener("dragleave", function () { dropEl.classList.remove("over"); });
    dropEl.addEventListener("drop", function (e) {
      if (!e.dataTransfer || !e.dataTransfer.files || !e.dataTransfer.files.length) return;
      e.preventDefault();
      dropEl.classList.remove("over");
      uploadFiles(e.dataTransfer.files, false);
    });
  }

  if (pickEl && fileInputEl) {
    pickEl.addEventListener("click", function () { fileInputEl.click(); });
  }
  if (fileInputEl) {
    fileInputEl.addEventListener("change", function () {
      uploadFiles(this.files, false);
      this.value = "";
    });
  }


  /* ---------- 启动 ---------- */
  renderTags();
  setIcon(iconEl ? iconEl.value : "");
  restoreDraft();
  onInput();
  setTab("edit");
})();
