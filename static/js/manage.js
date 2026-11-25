/* 后台管理页：改置顶量 / 创建时间 / 修改时间 / 状态，保存即写库 */
(function () {
  "use strict";
  function $(id) { return document.getElementById(id); }
  var list = $("mgList");
  if (!list) return;
  var search = $("mgSearch");
  var onlyDraft = $("mgDraft");
  var countEl = $("mgCount");
  var rows = Array.prototype.slice.call(list.querySelectorAll(".mg-row"));

  function applyFilter() {
    var q = (search && search.value || "").trim().toLowerCase();
    var draftOnly = !!(onlyDraft && onlyDraft.checked);
    var shown = 0;
    rows.forEach(function (row) {
      var ok = (!draftOnly || row.getAttribute("data-draft") === "1") &&
               (!q || (row.getAttribute("data-text") || "").indexOf(q) >= 0);
      row.hidden = !ok;
      if (ok) shown++;
    });
    if (countEl) countEl.textContent = "显示 " + shown + " / " + rows.length;
  }
  if (search) search.addEventListener("input", applyFilter);
  if (onlyDraft) onlyDraft.addEventListener("change", applyFilter);
  applyFilter();

  function markDraft(row, isDraft) {
    row.setAttribute("data-draft", isDraft ? "1" : "0");
    row.classList.toggle("is-draft", isDraft);
    var badge = row.querySelector(".mg-badge");
    if (badge) badge.textContent = isDraft ? "草稿" : "已发布";
  }

  list.addEventListener("click", function (e) {
    var btn = e.target.closest ? e.target.closest(".mg-save") : null;
    if (!btn) return;
    var row = btn.closest(".mg-row");
    if (!row) return;
    var id = row.getAttribute("data-id");
    var state = row.querySelector(".mg-state");
    var pinEl = row.querySelector(".mg-pin");
    var createdEl = row.querySelector(".mg-created");
    var updatedEl = row.querySelector(".mg-updated");
    var statusEl = row.querySelector(".mg-status");

    btn.disabled = true;
    if (state) state.textContent = "保存中…";
    postJSON("/api/manage/" + id, {
      pin: pinEl ? pinEl.value : 0,
      created: createdEl ? createdEl.value : "",
      updated: updatedEl ? updatedEl.value : "",
      status: statusEl ? statusEl.value : "published"
    }).then(function (j) {
      btn.disabled = false;
      if (!j || !j.ok) {
        if (state) state.textContent = (j && j.error) || "保存失败";
        toast((j && j.error) || "保存失败", "err");
        return;
      }
      if (pinEl) pinEl.value = j.pin;
      if (updatedEl && j.updated) updatedEl.value = String(j.updated).replace(" ", "T");
      if (createdEl && j.created) createdEl.value = String(j.created).replace(" ", "T");
      markDraft(row, j.status === "draft");
      if (state) state.textContent = "已保存 " + (j.updated || "");
      toast("已保存", "ok");
      applyFilter();
    }).catch(function (err) {
      btn.disabled = false;
      if (state) state.textContent = (err && err.message) || "网络错误";
      toast((err && err.message) || "网络错误，保存失败", "err");
    });
  });
})();
