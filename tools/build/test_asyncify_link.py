"""Rust and Emscripten must agree on one ABI for the final link."""

import unittest

from asyncify_link import game_link


class AsyncifyLinkTests(unittest.TestCase):
    def test_only_redundant_or_incompatible_defaults_are_removed(self):
        required = ["-fno-exceptions", "-sASYNCIFY=1", "-sABORTING_MALLOC=0"]
        obj = "path with spaces/game.o"
        self.assertEqual(
            game_link([obj, "-fwasm-exceptions", *required, "-sWASM_BIGINT"]),
            [obj, *required],
        )
        self.assertEqual(game_link(required), required)
        for args in (
            ["-sASYNCIFY=1"],
            ["-fno-exceptions"],
            [*required, "-fexceptions"],
            [*required, "-sWASM_BIGINT=0"],
        ):
            with self.subTest(args=args), self.assertRaises(ValueError):
                game_link(args)
