// Verified, resumable game resources. Save files and authentication never enter this cache.
(() => {
  const MAGIC = "WZCACHE1";
  const FULL = "wz-assets-v1";
  const PARTS = "wz-downloads-v1";
  const encoder = new TextEncoder();
  const hex = (bytes) =>
    [...new Uint8Array(bytes)].map((n) => n.toString(16).padStart(2, "0")).join("");
  const abort = (signal) => signal?.throwIfAborted();
  const storageError = () =>
    Error("Браузер не сохранил кэш. Освободи место на устройстве и повтори.");

  function create({
    files,
    urlFor,
    storage = globalThis.caches,
    fetcher = globalThis.fetch,
    crypto = globalThis.crypto,
    idleMs = 45000,
    attempts = 3,
    delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
    warn = console.warn,
  }) {
    const partKey = (name, i) => {
      const url = new URL(urlFor(name), globalThis.location?.href);
      url.searchParams.set("wz-part", i);
      return url.href;
    };
    async function cachesFor() {
      const caches = [];
      for (const name of [FULL, PARTS]) {
        try {
          caches.push(await storage.open(name));
        } catch {
          warn(storageError());
          caches.push(undefined);
        }
      }
      return caches;
    }
    async function read(cache, key) {
      try {
        const response = await cache?.match(key);
        if (response) return new Uint8Array(await response.arrayBuffer());
      } catch {
        warn(storageError());
      }
    }
    async function remove(cache, key) {
      try {
        await cache?.delete(key);
      } catch {
        warn(storageError());
      }
    }
    async function valid(bytes, spec, i) {
      const size = Math.min(spec.chunk_size, spec.size - i * spec.chunk_size);
      return (
        bytes.byteLength === size &&
        hex(await crypto.subtle.digest("SHA-256", bytes)) === spec.chunks[i]
      );
    }
    async function put(cache, key, bytes, required) {
      try {
        if (!cache) throw storageError();
        await cache.put(key, new Response(bytes));
        return true;
      } catch {
        if (required) throw storageError();
        warn(storageError());
        return false;
      }
    }
    async function finish(name, spec, full, parts, bytes, required) {
      let i = 0;
      const stream = new ReadableStream({
        async pull(controller) {
          try {
            if (i === spec.chunks.length) {
              controller.close();
              return;
            }
            const index = i++;
            if (bytes) {
              controller.enqueue(
                bytes.subarray(
                  index * spec.chunk_size,
                  Math.min((index + 1) * spec.chunk_size, spec.size),
                ),
              );
            } else {
              const part = await parts?.match(partKey(name, index));
              if (!part) throw storageError();
              controller.enqueue(new Uint8Array(await part.arrayBuffer()));
            }
          } catch (error) {
            controller.error(error);
          }
        },
      });
      try {
        if (!full) throw storageError();
        await full.put(
          urlFor(name),
          new Response(stream, {
            headers: {
              "Content-Length": String(spec.size),
              "Content-Type": name.endsWith("wasm")
                ? "application/wasm"
                : name.endsWith("js")
                  ? "application/javascript"
                  : "application/octet-stream",
            },
          }),
        );
      } catch {
        void stream.cancel().catch(() => {});
        if (required) throw storageError();
        warn(storageError());
        return;
      }
      for (let n = 0; n < spec.chunks.length; n++) {
        await remove(parts, partKey(name, n));
      }
    }

    async function download(name, { progress = () => {}, signal, bytes: wantBytes = true } = {}) {
      abort(signal);
      const spec = files[name];
      if (!spec || !crypto?.subtle)
        throw Error("Для загрузки файлов открой игру через HTTPS в актуальном браузере.");
      const [full, parts] = await cachesFor();
      const notify = (loaded, local = false, retry = 0) =>
        progress({ name, loaded, total: spec.size, local, retry });
      const cached = await read(full, urlFor(name));
      if (cached) {
        const data = cached;
        let good = data.length === spec.size;
        for (let i = 0; good && i < spec.chunks.length; i++) {
          abort(signal);
          good = await valid(
            data.subarray(i * spec.chunk_size, Math.min((i + 1) * spec.chunk_size, spec.size)),
            spec,
            i,
          );
          notify(Math.min((i + 1) * spec.chunk_size, spec.size), true);
        }
        if (good) return wantBytes ? data : undefined;
        await remove(full, urlFor(name));
      }
      if (!wantBytes && (!full || !parts)) throw storageError();
      const output = wantBytes ? new Uint8Array(spec.size) : undefined;
      let next = 0;
      async function commit(i, data) {
        if (!(await valid(data, spec, i))) {
          const error = Error(
            "Файл игры повреждён или обновился. Обнови страницу и повтори загрузку.",
          );
          error.permanent = true;
          throw error;
        }
        abort(signal);
        await put(parts, partKey(name, i), data, !wantBytes);
        output?.set(data, i * spec.chunk_size);
        next = Math.max(next, i + 1);
        notify(Math.min(next * spec.chunk_size, spec.size));
      }
      while (next < spec.chunks.length) {
        abort(signal);
        const saved = await read(parts, partKey(name, next));
        if (saved) {
          const data = saved;
          if (await valid(data, spec, next)) {
            output?.set(data, next * spec.chunk_size);
            next++;
            notify(Math.min(next * spec.chunk_size, spec.size), true);
            continue;
          }
          await remove(parts, partKey(name, next));
        }
        for (let attempt = 0; ; attempt++) {
          const controller = new AbortController();
          const stop = () => controller.abort(signal.reason);
          signal?.addEventListener("abort", stop, { once: true });
          let timer;
          const tick = () => {
            clearTimeout(timer);
            timer = setTimeout(() => controller.abort(), idleMs);
          };
          let reader;
          try {
            abort(signal);
            const start = next * spec.chunk_size;
            const end = Math.min(start + spec.chunk_size, spec.size) - 1;
            tick();
            const response = await fetcher(urlFor(name), {
              headers: { Range: `bytes=${start}-${end}` },
              cache: "no-store",
              signal: controller.signal,
            });
            if (response.status !== 200 && response.status !== 206)
              throw Error(`Не удалось загрузить файл (${response.status}).`);
            const partial = response.status === 206;
            if (
              partial &&
              response.headers.get("Content-Range") !== `bytes ${start}-${end}/${spec.size}`
            ) {
              throw Error("Сервер вернул неверный диапазон файла.");
            }
            if (!response.body) throw Error("Браузер не поддерживает потоковую загрузку файлов.");
            reader = response.body.getReader();
            let i = partial ? next : 0;
            let buffer = new Uint8Array(Math.min(spec.chunk_size, spec.size - i * spec.chunk_size));
            let used = 0;
            for (;;) {
              const { done, value } = await reader.read();
              tick();
              abort(signal);
              if (done) break;
              let offset = 0;
              while (offset < value.length) {
                if (i >= spec.chunks.length || (partial && i > start / spec.chunk_size))
                  throw Error("Сервер вернул лишние данные.");
                const take = Math.min(buffer.length - used, value.length - offset);
                buffer.set(value.subarray(offset, offset + take), used);
                used += take;
                offset += take;
                notify(
                  Math.max(Math.min(next * spec.chunk_size, spec.size), i * spec.chunk_size + used),
                );
                if (used === buffer.length) {
                  await commit(i++, buffer);
                  used = 0;
                  if (i < spec.chunks.length)
                    buffer = new Uint8Array(
                      Math.min(spec.chunk_size, spec.size - i * spec.chunk_size),
                    );
                }
              }
            }
            if (
              used ||
              (partial && i * spec.chunk_size < end + 1) ||
              (!partial && i !== spec.chunks.length)
            ) {
              throw Error("Загрузка прервалась до конца файла.");
            }
            break;
          } catch (error) {
            abort(signal);
            if (error.permanent || attempt + 1 >= attempts) throw error;
            notify(Math.min(next * spec.chunk_size, spec.size), false, attempt + 1);
            await delay(1000 * 2 ** attempt);
            // Complete chunks already committed by a fallback 200 survive this retry.
            if (next === spec.chunks.length) break;
          } finally {
            clearTimeout(timer);
            signal?.removeEventListener("abort", stop);
            await reader?.cancel().catch(() => {});
          }
        }
      }
      abort(signal);
      await finish(name, spec, full, parts, output, !wantBytes);
      abort(signal);
      notify(spec.size);
      return output;
    }

    async function importFile(file, { progress = () => {}, signal } = {}) {
      abort(signal);
      if (!crypto?.subtle)
        throw Error("Для импорта кэша открой игру через HTTPS в актуальном браузере.");
      const prefix = new Uint8Array(await file.slice(0, 12).arrayBuffer());
      if (prefix.length !== 12 || new TextDecoder().decode(prefix.subarray(0, 8)) !== MAGIC) {
        throw Error("Выбери пакет игры с расширением .wzcache.");
      }
      const length = new DataView(prefix.buffer).getUint32(8);
      if (length === 0 || length > 65536 || 12 + length > file.size)
        throw Error("Повреждён заголовок пакета кэша.");
      let entries;
      try {
        entries = JSON.parse(await file.slice(12, 12 + length).text());
      } catch {
        throw Error("Повреждён заголовок пакета кэша.");
      }
      if (!Array.isArray(entries) || entries.length > 3)
        throw Error("Неверный состав пакета кэша.");
      const seen = new Set();
      let offset = 12 + length;
      for (const entry of entries) {
        if (
          !entry ||
          !Object.hasOwn(files, entry.name) ||
          seen.has(entry.name) ||
          !Number.isSafeInteger(entry.size) ||
          entry.size <= 0 ||
          !/^[a-f0-9]{64}$/.test(entry.sha256)
        ) {
          throw Error("Неверный состав пакета кэша.");
        }
        seen.add(entry.name);
        entry.offset = offset;
        offset += entry.size;
        if (!Number.isSafeInteger(offset) || offset > file.size)
          throw Error("Пакет кэша скачан не полностью.");
      }
      if (offset !== file.size) throw Error("Размер пакета кэша не совпадает с заголовком.");
      const matching = entries.filter(
        (entry) =>
          entry.sha256 === files[entry.name].sha256 && entry.size === files[entry.name].size,
      );
      if (!matching.length) throw Error("Кэш от другой версии игры. Скачай актуальный пакет.");
      const [full, parts] = await cachesFor();
      if (!full || !parts) throw storageError();
      const total = matching.reduce((sum, entry) => sum + entry.size, 0);
      let loaded = 0;
      for (const entry of matching) {
        const spec = files[entry.name];
        for (let i = 0; i < spec.chunks.length; i++) {
          abort(signal);
          const start = i * spec.chunk_size;
          const data = new Uint8Array(
            await file
              .slice(
                entry.offset + start,
                entry.offset + Math.min(start + spec.chunk_size, entry.size),
              )
              .arrayBuffer(),
          );
          if (!(await valid(data, spec, i)))
            throw Error("Пакет кэша повреждён. Скачай его ещё раз.");
          abort(signal);
          await put(parts, partKey(entry.name, i), data, true);
          loaded += data.length;
          progress({ loaded, total, name: entry.name });
        }
        await finish(entry.name, spec, full, parts, undefined, true);
      }
      return { imported: matching.length, skipped: entries.length - matching.length };
    }
    return { download, importFile };
  }
  globalThis.WarzoneAssets = { create, magic: encoder.encode(MAGIC) };
})();
