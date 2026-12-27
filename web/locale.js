// The shell starts before the game profile is available. The previous language
// only applies to this page until the running client publishes its preferences.
globalThis.WarzoneLocale = (() => {
  const catalogs = __WEB_LOCALES__;
  const storageKey = "warzone-shell-language";
  let language = "ru";
  let plurals = new Intl.PluralRules(language);

  function text(key, params = {}) {
    const value = catalogs[language][key] ?? catalogs.en[key] ?? key;
    return value.replace(/\{([a-z][a-z0-9_]*)\}/g, (original, name) => params[name] ?? original);
  }

  function count(key, count) {
    const form = plurals.select(count);
    return text(`${key}_${form === "one" || form === "few" ? form : "other"}`, { count });
  }

  function select(next) {
    if (language === next || !Object.hasOwn(catalogs, next)) return;
    language = next;
    plurals = new Intl.PluralRules(language);
    document.documentElement.lang = language;
    for (const node of document.querySelectorAll("[data-i18n]")) {
      node.textContent = text(node.dataset.i18n);
    }
    for (const attr of ["aria-label", "alt", "title"]) {
      const marker = `data-i18n-${attr}`;
      for (const node of document.querySelectorAll(`[${marker}]`)) {
        node.setAttribute(attr, text(node.getAttribute(marker)));
      }
    }
    try {
      localStorage.setItem(storageKey, language);
    } catch {}
  }

  try {
    select(localStorage.getItem(storageKey));
  } catch {}
  return { text, count, select };
})();
