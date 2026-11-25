(function () {
  "use strict";

  function $(id) { return document.getElementById(id); }
  var list = $("mgList");
  if (!list) return;
  var rows = [].slice.call(list.querySelectorAll(".mg-row"));

  function msg(row, text, ok) {
    var el = row.querySelector(".mg-msg");
    el.textContent = text;
    el.className = "mg-msg small " + (ok ? "ok" : "err");
    if (ok) {
      clearTimeout(el._t);
      el._t = setTimeout(function () { el.textContent = ""; el.className = "mg-msg small dim"; }, 2500);
    }
  }

  rows.forEach(function (row) {
    var btn = row.querySelector(".mg-save");
    btn.addEventListener("click", function () {
      var payload = {
        pin: row.querySelector(".mg-pin").value,
        created: row.querySelector(".mg-created").value,
        updated: row.querySelector(".mg-updated").value,
        status: row.querySelector(".mg-status").value
      };
      btn.disabled = true;
      msg(row, "保存中…", true);
      window.postJSON("/api/manage/" + row.getAttribute("data-id"), payload).then(function (j) {
        if (!j.ok) throw new Error(j.error || "保存失败");
        row.querySelector(".mg-pin").value = j.pin;
        row.querySelector(".mg-created").value = j.created_input;
        row.querySelector(".mg-updated").value = j.updated_input;
        row.querySelector(".mg-status").value = j.status;
        row.setAttribute("data-status", j.status);
        var badge = row.querySelector(".mg-badge");
        badge.textContent = j.status === "draft" ? "草稿" : "已发布";
        badge.className = "mg-badge " + j.status;
        msg(row, "已保存 " + j.updated, true);
        filter();
      }).catch(function (e) {
        msg(row, e && e.message ? e.message : "保存失败", false);
      }).then(function () { btn.disabled = false; });
    });
  });

  var search = $("mgSearch");
  var onlyDraft = $("mgOnlyDraft");
  var count = $("mgCount");

  function filter() {
    var q = (search.value || "").trim().toLowerCase();
    var draftOnly = onlyDraft.checked;
    var shown = 0;
    rows.forEach(function (row) {
      var hay = (row.getAttribute("data-key") || "").toLowerCase();
      var hit = (!q || hay.indexOf(q) >= 0) &&
                (!draftOnly || row.getAttribute("data-status") === "draft");
      row.classList.toggle("hide", !hit);
      if (hit) shown++;
    });
    if (count) count.textContent = "显示 " + shown + " / " + rows.length;
  }

  if (search) search.addEventListener("input", filter);
  if (onlyDraft) onlyDraft.addEventListener("change", filter);
  filter();
})();
