(function () {
  const weekdays = ["星期日", "星期一", "星期二", "星期三", "星期四", "星期五", "星期六"];
  const pad = (value) => String(value).padStart(2, "0");

  function renderSnippetText(text, date = new Date()) {
    const values = {
      date: `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`,
      time: `${pad(date.getHours())}:${pad(date.getMinutes())}`,
      datetime: `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`,
      year: String(date.getFullYear()),
      month: pad(date.getMonth() + 1),
      day: pad(date.getDate()),
      weekday: weekdays[date.getDay()],
    };
    return String(text ?? "").replace(/\{\{\s*(date|time|datetime|year|month|day|weekday)\s*\}\}/gi, (_match, key) => values[key.toLowerCase()] ?? "");
  }

  window.YSyncSnippets = { render: renderSnippetText };
})();
