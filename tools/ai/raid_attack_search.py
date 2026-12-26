"""Spatial target priors for the attack root, with shared batched inference."""

import asyncio
import time
from collections import Counter
from concurrent.futures import ThreadPoolExecutor

import numpy as np

if __package__:
    from . import raid_attack_spatial as net
else:
    import raid_attack_spatial as net


def mix_shots(actions, prior, spatial, fraction=0.5):
    """Redistribute positive stationary shot mass among targets.

    The native search controls action type and initiator odds. This preserves
    the order of free actions relative to each possible choice of shooter.
    """
    if not 0 <= fraction <= 1:
        raise ValueError("Invalid spatial mixing weight")
    p, q = (np.asarray(z, dtype=np.float64) for z in (prior, spatial))
    for z in (p, q):
        if (
            z.shape != (len(actions),)
            or not np.isfinite(z).all()
            or (z < 0).any()
            or (z > 1).any()
            or abs(z.sum() - 1) > 1e-5
        ):
            raise ValueError("Invalid full action distribution")
    # Compact target slots first so the allocation is bounded by the menu.
    a = np.asarray(actions)
    if a.shape != (len(p), 5) or a.dtype.kind != "i":
        raise ValueError("Invalid native action menu")
    shot = a[:, 0] == 3
    targets, ids = np.unique(a[shot, 2], return_inverse=True)
    if (targets <= 0).any():
        raise ValueError("Invalid shot target")
    ids = ids.reshape(-1)
    result = p.copy()
    if not fraction or len(targets) < 2:
        return result.tolist()
    old = np.bincount(ids, p[shot], minlength=len(targets))
    new = np.bincount(ids, q[shot], minlength=len(targets))
    active = old > 0
    new[~active] = 0
    if not new.sum() or active.sum() < 2:
        return result.tolist()
    desired = (1 - fraction) * old + fraction * old.sum() * (new / new.sum())
    # Divide before multiplying. Tiny native probabilities should not cause
    # overflow when the spatial model assigns their target substantial mass.
    weights = np.divide(p[shot], old[ids], out=np.zeros(len(ids)), where=active[ids])
    result[shot] = weights * desired[ids]
    if (
        not np.isfinite(result).all()
        or (result > 1).any()
        or abs(result[shot].sum() - old.sum()) > 1e-9
    ):
        raise ValueError("Stationary shot mass changed")
    return result.tolist()


class SpatialBroker:
    """One inference thread serving a bounded group of sequential game slots."""

    def __init__(self, checkpoint, *, device="cpu", fraction=0.5, max_batch=12, delay=0.0015):
        if not (1 <= max_batch <= 32 and 0 <= delay <= 1 and 0 <= fraction <= 1):
            raise ValueError("Invalid batch settings")
        self.device = device
        self.fraction = fraction
        self.max_batch = max_batch
        self.delay = delay
        self.model = net.load(checkpoint, device)
        if self.model.volley is None:
            raise ValueError("Expected spatial volley weights")
        self.queue = asyncio.Queue(maxsize=64)
        self.executor = ThreadPoolExecutor(max_workers=1, thread_name_prefix="spatial-root")
        self.pending = None
        self.closed = False
        self.batches = Counter()
        self.requests = 0
        self.seconds = 0.0
        self.wait = 0.0
        self.max_wait = 0.0
        self.changed = 0
        self.shift = 0.0

    def predict_batch(self, items):
        boards = [r["chain_input"] for r in items]
        outputs = net.recommend(self.model, boards, self.device)
        return [
            dict(priors=mix_shots(b["actions"], r["prior"], z["priors"], self.fraction))
            for b, r, z in zip(boards, items, outputs, strict=True)
        ]

    async def predict(self, request):
        if self.closed:
            raise RuntimeError("The inference service is closed")
        t0 = time.monotonic()
        loop = asyncio.get_running_loop()
        future = loop.create_future()
        self.queue.put_nowait((request, future))
        if self.pending is None or self.pending.done():
            self.pending = loop.create_task(self._run())
        answer = await future
        elapsed = time.monotonic() - t0
        self.requests += 1
        self.wait += elapsed
        self.max_wait = max(self.max_wait, elapsed)
        return answer

    async def _run(self):
        loop = asyncio.get_running_loop()
        while not self.queue.empty():
            if self.queue.qsize() < self.max_batch:
                await asyncio.sleep(self.delay)
            batch = [
                self.queue.get_nowait() for _ in range(min(self.queue.qsize(), self.max_batch))
            ]
            live = [(x, f) for x, f in batch if not f.cancelled()]
            if not live:
                continue
            start = time.monotonic()
            try:
                replies = await loop.run_in_executor(
                    self.executor, self.predict_batch, [r for r, _ in live]
                )
                for (request, future), answer in zip(live, replies, strict=True):
                    shift = (
                        float(np.abs(np.subtract(request["prior"], answer["priors"])).sum()) * 0.5
                    )
                    self.shift += shift
                    self.changed += int(shift > 1e-9)
                    if not future.done():
                        future.set_result(answer)
            except Exception as exc:
                for _, future in live:
                    if not future.done():
                        future.set_exception(exc)
            self.seconds += time.monotonic() - start
            self.batches[len(live)] += 1

    def stats(self):
        return dict(
            requests=self.requests,
            changed=self.changed,
            mean_shift=self.shift / max(1, self.requests),
            batches={str(k): v for k, v in sorted(self.batches.items())},
            inference_s=self.seconds,
            latency_s=self.wait / max(1, self.requests),
            max_latency_s=self.max_wait,
        )

    def close(self):
        self.closed = True
        self.executor.shutdown(wait=True, cancel_futures=True)
