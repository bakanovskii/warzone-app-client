import assert from "node:assert/strict";
import test from "node:test";
import { locale } from "./locale.mjs";

function shell(storage) {
  const title = { dataset: { i18n: "nickname_title" } };
  const button = {
    getAttribute: () => "close",
    setAttribute(attr, value) {
      this[attr] = value;
    },
  };
  const document = {
    documentElement: { lang: "ru" },
    querySelectorAll: (selector) =>
      selector === "[data-i18n]" ? [title] : selector === "[data-i18n-aria-label]" ? [button] : [],
  };
  return { strings: locale(document, storage), document, title, button };
}

test("the loading screen follows the last game language and accepts profile changes", () => {
  const values = new Map();
  const storage = { getItem: values.get.bind(values), setItem: values.set.bind(values) };
  const first = shell(storage);
  assert.equal(first.strings.text("play"), "Играть");
  first.strings.select("en");
  const second = shell(storage);
  assert.equal(second.document.documentElement.lang, "en");
  assert.equal(second.title.textContent, "Change nickname");
  assert.equal(second.button["aria-label"], "Close");
  second.strings.select("ru");
  assert.equal(second.title.textContent, "Изменить ник");
  assert.equal(second.button["aria-label"], "Закрыть");
  assert.equal(shell(storage).strings.text("play"), "Играть");
});

test("gift and countdown grammar follows the active language, even without storage", () => {
  const { strings } = shell();
  assert.match(strings.count("update_countdown", 1), /1 секунду/);
  assert.match(strings.count("update_countdown", 2), /2 секунды/);
  assert.match(strings.count("update_countdown", 5), /5 секунд/);
  strings.select("en");
  assert.match(strings.count("gift_received", 1), /1 banknote /);
  assert.match(strings.count("gift_received", 21), /21 banknotes /);
  assert.equal(
    strings.text("game_stopped", { message: "{message}" }),
    "The game stopped. {message}",
  );
  strings.select("zh");
  assert.match(strings.count("gift_received", 2), /2 张/);
});
