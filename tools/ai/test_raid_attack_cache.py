import gzip
import json
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from unittest.mock import patch

if __package__:
    from . import raid_attack_cache as cache
    from .test_raid_attack_spatial import fixture
else:
    import raid_attack_cache as cache
    from test_raid_attack_spatial import fixture


def write(path, rows):
    path.write_bytes(gzip.compress(b"".join(json.dumps(r).encode() + b"\n" for r in rows), mtime=0))


class AttackCacheTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        d = Path(tmp.name)
        self.games = d / "games"
        self.games.mkdir()
        self.args = d / "boards.gz", d / "labels.gz", self.games
        self.cache = d / "cache"
        self.file = self.cache / "dataset.bin"
        boards, labels = [], []
        for i in range(2):
            name = next(str(k) for k in range(100) if cache.training.base.held(str(k)) == bool(i))
            board, label = fixture()
            board.update(index=i, family=name)
            label.update(index=i, family=name)
            if i:
                for g in label["games"]:
                    g.update(ids=None, visits=None, legal=None, chosen=None)
            boards.append(board)
            labels.append(label)
            row = dict(
                input=board["input"],
                chosen=1,
                visits=[14, 2, 16, 0],
                move_fire=[1],
                origin_fire=[0],
            )
            game = dict(
                family=name,
                index=i,
                plies=6,
                stop="repetition" if i else "terminal",
                stars=None if i else 1,
                rows=[dict(row, ply=n) for n in (0, 2, 4)],
            )
            write(self.games / f"{i}.json.gz", [game])
        write(self.args[0], boards)
        write(self.args[1], labels)
        self.labels = labels

    def load(self):
        return cache.cached_dataset(*self.args, self.cache)

    def test_exact_cold_and_warm_private_views(self):
        reference = cache.training.dataset(*self.args)
        fresh = self.load()
        with (
            patch.object(cache.training, "dataset", side_effect=AssertionError),
            patch.object(gzip, "open", side_effect=AssertionError),
        ):
            warm = self.load()
            for train, test, counts in (fresh, warm):
                self.assertEqual(counts, reference[2])
                self.assertEqual(list(test), list(reference[1]))
                for group, expected in zip(
                    (train, *test.values()), (reference[0], *reference[1].values()), strict=True
                ):
                    for (x, p, y), (a, b, c) in zip(group, expected, strict=True):
                        self.assertEqual(list(x), list(a))
                        self.assertEqual(x["chosen"], a["chosen"])
                        for k in (x.keys() - {"chosen"}) | {"p", "y"}:
                            old = dict(a, p=b, y=c)[k]
                            new = dict(x, p=p, y=y)[k]
                            self.assertEqual(old.dtype, new.dtype)
                            self.assertEqual(old.shape, new.shape)
                            self.assertEqual(old.tobytes(), new.tobytes())
            warm[0][0][0]["command"][0, 0] = 99
            self.assertNotEqual(self.load()[0][0][0]["command"][0, 0], 99)

    def test_changed_sources_and_failed_publication(self):
        self.load()
        old = self.file.read_bytes()
        self.labels[0]["games"][0]["chosen"] = 1
        write(self.args[1], self.labels)
        with patch.object(cache.os, "replace", side_effect=OSError):
            with self.assertRaises(OSError):
                self.load()
        self.assertEqual(list(self.cache.iterdir()), [self.file])
        self.assertEqual(self.file.read_bytes(), old)
        self.assertEqual(self.load()[0][0][0]["chosen"], 1)
        path = self.games / "1.json.gz"
        path.rename(self.games / "new.json.gz")
        with patch.object(cache.training, "dataset", wraps=cache.training.dataset) as prepare:
            self.load()
            self.assertEqual(prepare.call_count, 1)
            with patch.object(cache.training.net.motion, "__file__", str(Path(__file__))):
                self.load()
            self.assertEqual(prepare.call_count, 2)

    def test_concurrent_build_with_unpublished_snapshot(self):
        self.cache.mkdir()
        (self.cache / ".dataset-aborted.tmp").write_bytes(b"partial")
        with (
            patch.object(cache.training, "dataset", wraps=cache.training.dataset) as prepare,
            ThreadPoolExecutor(max_workers=2) as pool,
        ):
            a, b = [pool.submit(self.load) for _ in range(2)]
            self.assertEqual(a.result(timeout=5)[2], b.result(timeout=5)[2])
            self.assertEqual(prepare.call_count, 1)

    def test_partial_or_damaged_snapshot(self):
        self.load()
        old = self.file.read_bytes()
        for bad in (b"", old[:-1], bytes([old[0] ^ 1]) + old[1:]):
            self.file.write_bytes(bad)
            with self.assertRaises(ValueError):
                self.load()

    def test_input_changes_during_build_and_disk_limit(self):
        original = cache.training.dataset

        def changed(*args):
            data = original(*args)
            self.labels[0]["games"][0]["chosen"] = 1
            write(self.args[1], self.labels)
            return data

        with patch.object(cache.training, "dataset", changed):
            with self.assertRaisesRegex(ValueError, "changed during"):
                self.load()
        with patch.object(cache, "_LIMIT", 256):
            with self.assertRaisesRegex(ValueError, "disk budget"):
                self.load()
        self.assertFalse(self.file.exists())


if __name__ == "__main__":
    unittest.main()
